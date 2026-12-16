// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A choice group's branches settled and taken, and the body of a branch
//! not taken cancelled (PROC 2.0.0 draft, `CHOICE_GROUP`).

use super::{Applying, apply, definition, ended};
use crate::execution::{self};
use crate::executor::ExecutorError;
use crate::moves::{self as store_moves};
use crate::timing;
use crate::timing::conditions::proposals::Proposing;
use crate::transition::Recording;
use crate::unit::{State, Unit};
use ferrotask_engine::advance as engine_advance;
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::condition::armed::Basis;
use ferrotask_engine::group::aggregate::Progress;
use ferrotask_engine::group::choice::{self, Choice};
use ferrotask_engine::group::guards;
use ferrotask_engine::history::{self, Attribution, Header, Move as HistoryMove};
use ferrotask_engine::lifecycle::{Cause, EngineMove, Item};
use ferrotask_engine::moves::confirmation::Effect;
use ferrotask_engine::moves::proposal::Target;
use ferrotask_engine::phase::Place;
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::choice_group::ChoiceGroup;
use openehr_proc::draft::proc_2_0::definition::choice_kind::ChoiceKind;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use uuid::Uuid;

/// How far the body reached for the choice group `group` has got.
pub(super) fn body_progress(state: &State, group: &GroupExecution) -> Progress {
    let mut progress = Progress::NotEnabled;
    for (task, _) in state.tasks() {
        if !state.within(task, &group.uid) {
            continue;
        }
        let started = task.start_time.is_some()
            || matches!(
                task.state,
                TaskState::Underway | TaskState::Suspended | TaskState::Completed
            );
        if started {
            return Progress::Started;
        }
        if task.state == TaskState::Available || task.available_time.is_some() {
            progress = Progress::Enabled;
        }
    }
    progress
}

/// Cancels the open records of the body reached for the overridden branch
/// of `group`, none of which has started, as the end of their scope.
pub(super) async fn cancel_body(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    state: &State,
    group: &GroupExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let mut items = Vec::new();
    let mut events = Vec::new();
    for (task, row_version) in state.tasks() {
        if !state.within(task, &group.uid) || ended(&task.state)? {
            continue;
        }
        let header = Header::new(now, Attribution::system());
        let step = history::transition(
            &HistoryMove {
                item: Item::Task(state.facts(task)?),
                from: &task.state,
                verb: &TaskTransition::Cancel,
                cause: &Cause::Engine(EngineMove::ScopeEnded),
            },
            &header,
            None,
        )?;
        let mut cancelled = task.clone();
        cancelled.state = step.to().clone();
        cancelled.end_time = Some(Box::new(header.time().clone()));
        events.push(step.event(header, task, &cancelled)?);
        items.push((ItemExecution::from(cancelled), Some(row_version)));
    }
    for (inner, row_version) in state.groups() {
        if inner.uid == group.uid
            || ended(&inner.state)?
            || !state.enclosing(inner.parent.as_ref()).contains(&&group.uid)
        {
            continue;
        }
        if let Some((moved, event)) = engine_advance::group_moved(inner, TaskState::Cancelled, now)?
        {
            items.push((ItemExecution::from(moved), Some(row_version)));
            events.push(event);
        }
    }
    if !events.is_empty() {
        timing::write(tx, execution_id, &[], &items, events, recording).await?;
    }
    Ok(())
}

/// Lets the choice group `uid` choose, as [`super::settle_open`] does for each.
pub(super) async fn settle<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    uid: &HierObjectId,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let state = tx.state(execution_id, recording.keys()).await?;
    let Some((group, row_version)) = state.group(uid) else {
        return Ok(Vec::new());
    };
    let choice = definition(&state, group).ok_or(ExecutorError::NotInDefinition)?;
    if group.chosen_branch.is_some() || ended(&group.state)? {
        return Ok(Vec::new());
    }
    let pending = store_moves::pending(tx, execution_id, group.uid.value())
        .await
        .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    if pending
        .iter()
        .any(|stored| stored.record.kind == ProposalKind::Choice)
    {
        return Ok(Vec::new());
    }
    let stored = execution::values(tx, execution_id, recording.subject).await?;
    let visible = timing::read_by(&state, Some(&group.uid), &stored);
    let guarded = guards::evaluate(&state.definition, choice, &visible, None, None)
        .map_err(|error| ExecutorError::Guards(Box::new(error)))?;
    match choice::choose(choice, &guarded.guards).map_err(ExecutorError::Choice)? {
        Choice::Wait => {
            if choice.choice_kind == ChoiceKind::Performer && group.state == TaskState::Planned {
                moved_group(
                    tx,
                    execution_id,
                    group,
                    row_version,
                    TaskState::Available,
                    now,
                    recording,
                )
                .await?;
            }
            Ok(Vec::new())
        }
        Choice::NoBranch => {
            moved_group(
                tx,
                execution_id,
                group,
                row_version,
                TaskState::Cancelled,
                now,
                recording,
            )
            .await?;
            crate::advance::after(
                tx,
                cdr,
                execution_id,
                Place {
                    plan_execution: &group.plan_execution,
                    parent: group.parent.as_ref(),
                },
                now,
                recording,
            )
            .await
        }
        Choice::Branch(branch) => {
            take(
                tx,
                cdr,
                &state,
                group,
                choice,
                &branch,
                &guarded.basis,
                now,
                recording,
            )
            .await
        }
    }
}

/// Lets the choice of `branch` take effect, or proposes it, as the group's
/// `confirmation` and the `origin` of what its guards read say.
#[expect(
    clippy::too_many_arguments,
    reason = "one choice reads the records, the definition and the history's recording"
)]
pub(super) async fn take<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    state: &State,
    group: &GroupExecution,
    choice: &ChoiceGroup,
    branch: &str,
    basis: &Basis,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    match choice::effect(choice, basis.origin).map_err(ExecutorError::Choice)? {
        Effect::AtOnce => apply(
            tx,
            cdr,
            execution_id,
            Applying {
                group: &group.uid,
                branch,
                attribution: Attribution::system(),
                reason: None,
                now,
            },
            recording,
        )
        .await
        .map(|(_, moved)| moved),
        Effect::Propose => {
            timing::conditions::proposals::propose(
                tx,
                state,
                Proposing {
                    target: &group.uid,
                    kind: ProposalKind::Choice,
                    source: format!("{}/branches", group.item_id),
                    transition: None,
                    branch_id: Some(branch.to_owned()),
                    priority: None,
                    arguments: None,
                    on: Target::Scope,
                    basis: &basis.variables,
                },
                now,
                recording,
            )
            .await?;
            Ok(Vec::new())
        }
    }
}

/// Moves the group execution `group` to `to` with its aggregate event.
async fn moved_group(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    group: &GroupExecution,
    row_version: i64,
    to: TaskState,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    if let Some((moved, event)) = engine_advance::group_moved(group, to, now)? {
        timing::write(
            tx,
            execution_id,
            &[],
            &[(ItemExecution::from(moved), Some(row_version))],
            vec![event],
            recording,
        )
        .await?;
    }
    Ok(())
}
