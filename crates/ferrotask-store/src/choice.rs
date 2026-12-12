// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Choice groups at run time (PROC 2.0.0 draft, `CHOICE_GROUP`,
//! "Aggregate state" and "Engine moves, confirmation and the never-list";
//! `docs/architecture.md` section 7.4).
//!
//! `settle_open` lets every open choice group of an active execution that
//! has no branch chosen choose: its guards are evaluated over the values in
//! its scope ([`ferrotask_engine::group::guards`]), and a chosen branch
//! takes effect at once or is proposed as the group's `confirmation` and
//! the origin of what the guards read say. A `performer` choice waits as
//! `available`; a choice that chooses no branch ends `cancelled`.
//! `apply` records the choice on the group's scope under its row version
//! ([`crate::scope::choose`]), writes `chosen_branch` with its
//! `branch_chosen` or `branch_overridden` event and reaches the chosen
//! body. No specification governs the store: our own design.

use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::condition::context::Origin;
use ferrotask_engine::group::aggregate::Progress;
use ferrotask_engine::group::choice::Guards;
use ferrotask_engine::group::choice::{self, Choice};
use ferrotask_engine::group::guards;
use ferrotask_engine::history::{self, Attribution, Header, Pending};
use ferrotask_engine::history::{ItemExecution as HistoryItem, Move as HistoryMove};
use ferrotask_engine::lifecycle::{Cause, EngineMove, Item};
use ferrotask_engine::moves::Stamp;
use ferrotask_engine::moves::confirmation::Effect;
use ferrotask_engine::moves::proposal::{
    self, Act as ProposalAct, Candidate, Decided, Decider, Prior, Target,
};
use ferrotask_engine::phase::{self, Place};
use ferrotask_engine::{advance as engine_advance, lifecycle};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::choice_group::ChoiceGroup;
use openehr_proc::draft::proc_2_0::definition::choice_kind::ChoiceKind;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::execution::{self, ExecutionError, Stored};
use crate::executor::{ExecutorError, minter};
use crate::history::Head;
use crate::moves::{self as store_moves, MoveError};
use crate::scope::{self, Read, ScopeError};
use crate::timing::{self, State};
use crate::transition::Recording;

/// The choice group definition of the group execution `group` in `state`.
fn definition<'a>(state: &'a State, group: &GroupExecution) -> Option<&'a ChoiceGroup> {
    match phase::plan_item(&state.definition, &group.item_id)? {
        PlanItem::ChoiceGroup(choice) => Some(choice),
        _ => None,
    }
}

fn ended(state: &TaskState) -> Result<bool, ExecutorError> {
    Ok(lifecycle::outcome(state)
        .map_err(ExecutorError::State)?
        .is_terminal())
}

/// Lets every open choice group of `execution_id` with no branch chosen
/// choose, and returns the tasks the choices moved, for the caller to run
/// [`crate::executor::after_move`] on. A suspended execution chooses
/// nothing ("Aggregate state", Suspending an execution).
///
/// # Errors
///
/// Returns [`ExecutorError::Guards`] for a guard that cannot be evaluated,
/// and another [`ExecutorError`] for a step the engine refuses or a read or
/// write that fails; the caller rolls `tx` back.
pub(crate) async fn settle_open<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    execution_id: Uuid,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let groups: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM item_execution WHERE execution_id = $1 AND is_group \
         AND state IN ('planned', 'available', 'underway', 'suspended')",
    )
    .bind(execution_id)
    .fetch_one(&mut *tx)
    .await?;
    if groups == 0 {
        return Ok(Vec::new());
    }
    let state = State::read(tx, execution_id, recording.subject).await?;
    if state.work_plan.record.status != ExecutionStatus::Active {
        return Ok(Vec::new());
    }
    let mut open = Vec::new();
    for (group, _) in state.groups() {
        if group.chosen_branch.is_none()
            && !ended(&group.state)?
            && definition(&state, group).is_some()
        {
            open.push(group.uid.clone());
        }
    }
    let mut moved = Vec::new();
    for uid in open {
        moved.extend(Box::pin(settle(tx, cdr, execution_id, &uid, now, recording)).await?);
    }
    Ok(moved)
}

/// Lets the event of the branch at `index` of the event choice group `uid`
/// choose that branch, when the group has chosen none and is open, and
/// returns the tasks the choice moved (PROC 2.0.0 draft, `CHOICE_GROUP`,
/// `choice_kind` `event`: the branch whose event occurs first).
///
/// # Errors
///
/// As [`settle_open`].
pub(crate) async fn occurred<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    execution_id: Uuid,
    uid: &HierObjectId,
    index: usize,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let state = State::read(tx, execution_id, recording.subject).await?;
    let Some(group) = state
        .groups()
        .find(|(group, _)| &group.uid == uid)
        .map(|(group, _)| group.clone())
    else {
        return Ok(Vec::new());
    };
    let choice = definition(&state, &group).ok_or(ExecutorError::NotInDefinition)?;
    if group.chosen_branch.is_some()
        || ended(&group.state)?
        || state.work_plan.record.status != ExecutionStatus::Active
    {
        return Ok(Vec::new());
    }
    let branch = choice
        .branches
        .get(index)
        .ok_or(ExecutorError::NotInDefinition)?
        .id
        .clone();
    let stored = execution::values(tx, execution_id, recording.subject).await?;
    let visible = timing::read_by(&state, Some(&group.uid), &stored);
    let guarded = guards::evaluate(&state.definition, choice, &visible, Some(&branch), None)
        .map_err(|error| ExecutorError::Guards(Box::new(error)))?;
    match choice::choose(choice, &guarded.guards).map_err(ExecutorError::Choice)? {
        Choice::Branch(chosen) => {
            take(
                tx,
                cdr,
                &state,
                &group,
                choice,
                &chosen,
                guarded.origin,
                now,
                recording,
            )
            .await
        }
        Choice::Wait | Choice::NoBranch => Ok(Vec::new()),
    }
}

/// Lets the choice group `uid` choose, as [`settle_open`] does for each.
async fn settle<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    execution_id: Uuid,
    uid: &HierObjectId,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let state = State::read(tx, execution_id, recording.subject).await?;
    let Some((group, row_version)) = state
        .groups()
        .find(|(group, _)| &group.uid == uid)
        .map(|(group, row_version)| (group.clone(), row_version))
    else {
        return Ok(Vec::new());
    };
    let choice = definition(&state, &group).ok_or(ExecutorError::NotInDefinition)?;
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
                    &group,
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
                &group,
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
                &group,
                choice,
                &branch,
                guarded.origin,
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
async fn take<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    state: &State,
    group: &GroupExecution,
    choice: &ChoiceGroup,
    branch: &str,
    origin: Origin,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    match choice::effect(choice, origin).map_err(ExecutorError::Choice)? {
        Effect::AtOnce => {
            apply(
                tx,
                cdr,
                execution_id,
                Applying {
                    group: &group.uid,
                    branch,
                    attribution: Attribution::system(),
                    kind: StructureEventKind::BranchChosen,
                    reason: None,
                    now,
                },
                recording,
            )
            .await
        }
        Effect::Propose => {
            propose(
                tx,
                execution_id,
                state,
                group,
                branch,
                origin,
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
    tx: &mut PgConnection,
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

/// Proposes the choice of `branch` for `group`, unless the same move was
/// rejected and no variable it rests on changed since.
#[expect(
    clippy::too_many_arguments,
    reason = "one proposal reads the records, the choice and the history's recording"
)]
async fn propose(
    tx: &mut PgConnection,
    execution_id: Uuid,
    state: &State,
    group: &GroupExecution,
    branch: &str,
    origin: Origin,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    // NOTE: PROC 2.0.0 draft, PROPOSAL.basis: the patient-derived variables the move rests on; every one the plan declares is named, so a change of any lets the move be proposed again.
    let basis: Vec<String> = match origin {
        Origin::Patient => state
            .definition
            .context
            .iter()
            .flatten()
            .filter_map(patient_derived)
            .collect(),
        Origin::Workflow => Vec::new(),
    };
    let prior = prior(tx, execution_id, group, branch, &basis, recording).await?;
    if prior == Prior::RejectedBasisUnchanged {
        return Ok(());
    }
    let uid = minter()?();
    let made = proposal::propose(
        Candidate {
            uid,
            work_plan_execution: state.work_plan.record.uid.clone(),
            target: group.uid.clone(),
            kind: ProposalKind::Choice,
            transition: None,
            branch_id: Some(branch.to_owned()),
            basis,
        },
        &Target::Scope,
        prior,
        Stamp { sequence: 0, now },
    )
    .map_err(ExecutorError::Proposal)?;
    store_moves::propose(
        tx,
        execution_id,
        &made.proposal,
        recording,
        vec![Pending::new(ExecutionEvent::from(made.event))?],
    )
    .await
    .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    Ok(())
}

/// The name of a patient-derived context variable.
fn patient_derived(
    variable: &openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable,
) -> Option<String> {
    use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
    let (name, patient) = match variable {
        ContextVariable::ConstantVariable(v) => (&v.name, v.patient_derived),
        ContextVariable::ExternalVariable(v) => (&v.name, v.patient_derived),
        ContextVariable::LocalVariable(v) => (&v.name, v.patient_derived),
        ContextVariable::ParameterVariable(v) => (&v.name, v.patient_derived),
    };
    patient.then(|| name.clone())
}

/// The latest earlier proposal for choosing `branch` of `group`: pending,
/// rejected with a variable of its basis changed since, or rejected with
/// none changed.
async fn prior(
    tx: &mut PgConnection,
    execution_id: Uuid,
    group: &GroupExecution,
    branch: &str,
    basis: &[String],
    recording: Recording<'_>,
) -> Result<Prior, ExecutorError> {
    let latest: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT proposal_state, record -> 'decided_time' ->> 'value' FROM proposal \
         WHERE execution_id = $1 AND target = $2 AND record ->> 'kind' = 'choice' \
         AND record ->> 'branch_id' = $3 \
         ORDER BY record -> 'created_time' ->> 'value' DESC, proposal_id DESC LIMIT 1",
    )
    .bind(execution_id)
    .bind(group.uid.value())
    .bind(branch)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((state, decided)) = latest else {
        return Ok(Prior::None);
    };
    match state.as_str() {
        "pending" => Ok(Prior::Pending),
        "rejected" => {
            let decided = decided.unwrap_or_default();
            let values = execution::values(tx, execution_id, recording.subject).await?;
            let changed = values.iter().any(|value| {
                basis.contains(&value.variable) && value.as_of.value.as_str() > decided.as_str()
            });
            Ok(if changed {
                Prior::RejectedBasisChanged
            } else {
                Prior::RejectedBasisUnchanged
            })
        }
        _ => Ok(Prior::None),
    }
}

/// One choice to apply: the group, the branch, who chose and how.
#[derive(Debug, Clone)]
pub(crate) struct Applying<'a> {
    /// The choice group execution.
    pub(crate) group: &'a HierObjectId,
    /// The chosen branch.
    pub(crate) branch: &'a str,
    /// Who chose it: the engine, or a person.
    pub(crate) attribution: Attribution,
    /// `branch_chosen` or `branch_overridden`.
    pub(crate) kind: StructureEventKind,
    /// The coded reason a performer gave.
    pub(crate) reason: Option<&'a DvCodedText>,
    /// The instant of the choice.
    pub(crate) now: &'a ZonedDateTime,
}

/// Records the choice of `applying.branch` on its group, under the group's
/// scope row version, and reaches the chosen body, returning the tasks the
/// reach moved.
///
/// # Errors
///
/// Returns [`ExecutorError::Scope`] for a group whose scope has decided or
/// changed, and another [`ExecutorError`] when a read or write fails.
pub(crate) async fn apply<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    execution_id: Uuid,
    applying: Applying<'_>,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let state = State::read(tx, execution_id, recording.subject).await?;
    let (group, row_version) = state
        .groups()
        .find(|(group, _)| &group.uid == applying.group)
        .map(|(group, row_version)| (group.clone(), row_version))
        .ok_or(ExecutionError::Inconsistent)?;
    let choice = definition(&state, &group).ok_or(ExecutorError::NotInDefinition)?;
    let body = choice
        .branches
        .iter()
        .find(|branch| branch.id == applying.branch)
        .map(|branch| branch.body.as_ref().clone())
        .ok_or(ExecutorError::NotInDefinition)?;
    let group_id = execution::uuid(&group.uid)?;
    let live = scope::live_of(tx, execution_id, group_id)
        .await?
        .ok_or(ExecutionError::Inconsistent)?;
    let header = Header::new(applying.now, applying.attribution);
    let header = match applying.reason {
        Some(reason) => header.with_reason(reason.clone()),
        None => header,
    };
    let event = history::shape(
        header,
        applying.kind,
        Some(group.uid.clone()),
        Some(applying.branch.to_owned()),
        None,
    )?;
    let mut chosen = group.clone();
    chosen.chosen_branch = Some(applying.branch.to_owned());
    timing::write(
        tx,
        execution_id,
        &[],
        &[(ItemExecution::from(chosen.clone()), Some(row_version))],
        vec![event],
        recording,
    )
    .await?;
    let seq = crate::history::last(tx, execution_id)
        .await
        .map_err(ExecutionError::from)?
        .ok_or(ExecutionError::Inconsistent)?
        .seq;
    if group.chosen_branch.is_some() {
        scope::redecide(tx, live.id, live.row_version, applying.branch).await?;
    } else {
        // NOTE: PROC 2.0.0 draft, CHOICE_GROUP: once a branch is chosen no other branch's event can choose, so their scopes are left and their events disarmed.
        let unchosen: Vec<Read> = scope::branches_of(tx, execution_id, group_id)
            .await?
            .into_iter()
            .filter(|row| row.branch.as_deref() != Some(applying.branch))
            .map(|row| Read {
                scope: row.id,
                expected: row.row_version,
            })
            .collect();
        scope::choose(
            tx,
            Read {
                scope: live.id,
                expected: live.row_version,
            },
            applying.branch,
            &unchosen,
            seq,
        )
        .await?;
    }
    crate::advance::reach_member(
        tx,
        cdr,
        execution_id,
        &body,
        &chosen,
        applying.now,
        recording,
    )
    .await
}

/// A performer's `choose_branch`.
#[derive(Debug, Clone)]
pub struct Choosing<'a> {
    /// The choice group execution.
    pub group: Uuid,
    /// The row version of the group's scope the caller read.
    pub scope_version: i64,
    /// The branch the performer chooses.
    pub branch: &'a str,
    /// The coded reason, which `override = with_reason` asks for.
    pub reason: Option<&'a DvCodedText>,
    /// The performer, the events' actor.
    pub actor: &'a PartyProxy,
    /// The instant of the choice.
    pub now: &'a ZonedDateTime,
}

/// Runs `choose_branch` (PROC 2.0.0 draft, "Task operations") in one
/// transaction and returns the history head it made.
///
/// A choice group that waits for a performer takes the branch at once, as
/// `branch_chosen`. Any other choice is an override of the branch the rule
/// chose, or would choose, which `override` admits before the chosen body
/// has started, recorded as `branch_overridden`; the body reached for the
/// overridden branch is cancelled.
///
/// # Errors
///
/// Returns [`ExecutorError::Scope`] with a conflict for a stale scope row
/// version, [`ExecutorError::Override`] for a choice `override` forbids or a
/// chosen body that has started, [`ExecutorError::Choice`] for a branch the
/// group does not have, and another [`ExecutorError`] when a read or write
/// fails; nothing is then stored.
pub async fn choose_branch<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    choosing: Choosing<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let mut tx = pool.begin().await?;
    let stored = execution::item(&mut tx, choosing.group, recording.subject).await?;
    let execution_id = stored.execution_id;
    let ItemExecution::GroupExecution(group) = stored.record else {
        return Err(ExecutorError::NotAGroup);
    };
    let state = State::read(&mut tx, execution_id, recording.subject).await?;
    let choice = definition(&state, &group).ok_or(ExecutorError::NotAGroup)?;
    let live = scope::live_of(&mut tx, execution_id, choosing.group)
        .await?
        .ok_or(ScopeError::Left)?;
    if live.row_version != choosing.scope_version {
        return Err(ScopeError::Conflict {
            expected: choosing.scope_version,
        }
        .into());
    }
    if ended(&group.state)? {
        return Err(ScopeError::Left.into());
    }
    let attribution = Attribution::new(EventSource::Performer, Some(choosing.actor.clone()))?;
    let waiting = choice.choice_kind == ChoiceKind::Performer && group.chosen_branch.is_none();
    let kind = if waiting {
        choice::choose(choice, &Guards::Performer(Some(choosing.branch.to_owned())))
            .map_err(ExecutorError::Choice)?;
        StructureEventKind::BranchChosen
    } else {
        let stored_values = execution::values(&mut tx, execution_id, recording.subject).await?;
        let visible = timing::read_by(&state, Some(&group.uid), &stored_values);
        let rule = if let Some(chosen) = &group.chosen_branch {
            chosen.clone()
        } else {
            let guarded = guards::evaluate(&state.definition, choice, &visible, None, None)
                .map_err(|error| ExecutorError::Guards(Box::new(error)))?;
            match choice::choose(choice, &guarded.guards).map_err(ExecutorError::Choice)? {
                Choice::Branch(branch) => branch,
                Choice::NoBranch | Choice::Wait => String::new(),
            }
        };
        let progress = body_progress(&state, &group);
        if rule.is_empty() {
            choice::branch_of(choice, choosing.branch).map_err(ExecutorError::Choice)?;
            choice::overridable(choice, choosing.reason).map_err(ExecutorError::Override)?;
        } else {
            choice::override_branch(choice, &rule, choosing.branch, progress, choosing.reason)
                .map_err(ExecutorError::Override)?;
        }
        if group.chosen_branch.is_some() {
            cancel_body(
                &mut tx,
                execution_id,
                &state,
                &group,
                choosing.now,
                recording,
            )
            .await?;
        }
        StructureEventKind::BranchOverridden
    };
    let moved = apply(
        &mut tx,
        cdr,
        execution_id,
        Applying {
            group: &group.uid,
            branch: choosing.branch,
            attribution,
            kind,
            reason: choosing.reason,
            now: choosing.now,
        },
        recording,
    )
    .await?;
    crate::executor::after_moves(&mut tx, cdr, execution_id, moved, choosing.now, recording)
        .await?;
    let head = crate::history::last(&mut tx, execution_id)
        .await
        .map_err(ExecutionError::from)?
        .ok_or(ExecutionError::Inconsistent)?;
    tx.commit().await?;
    Ok(head)
}

/// How far the body reached for the choice group `group` has got.
fn body_progress(state: &State, group: &GroupExecution) -> Progress {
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
async fn cancel_body(
    tx: &mut PgConnection,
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
        let (to, event) = history::transition(
            &HistoryItem {
                uid: task.uid.clone(),
                item_id: task.item_id.clone(),
                execution_number: task.execution_number,
            },
            &HistoryMove {
                item: Item::Task(state.facts(task)?),
                from: &task.state,
                verb: &TaskTransition::Cancel,
                cause: &Cause::Engine(EngineMove::ScopeEnded),
            },
            Header::new(now, Attribution::system()),
            Vec::new(),
            None,
        )?;
        let mut cancelled = task.clone();
        cancelled.state = to;
        cancelled.end_time = Some(Box::new(
            Header::new(now, Attribution::system()).time().clone(),
        ));
        items.push((ItemExecution::from(cancelled), Some(row_version)));
        events.push(event);
    }
    for (inner, row_version) in state.groups() {
        if inner.uid == group.uid || ended(&inner.state)? || !group_within(state, inner, &group.uid)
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

/// Whether the group execution `inner` sits inside the group `outer`.
fn group_within(state: &State, inner: &GroupExecution, outer: &HierObjectId) -> bool {
    let mut parent = inner.parent.as_ref();
    let mut steps = 0_usize;
    while let Some(uid) = parent {
        if uid == outer {
            return true;
        }
        steps = steps.saturating_add(1);
        if steps > state.items.len() {
            return false;
        }
        parent = state
            .groups()
            .find(|(other, _)| &other.uid == uid)
            .and_then(|(other, _)| other.parent.as_ref());
    }
    false
}

/// A person's `confirm_move` or `reject_move` of a pending proposal.
#[derive(Debug, Clone)]
pub struct Deciding<'a> {
    /// The proposal's uid.
    pub proposal: &'a str,
    /// Whether the person may decide it ("Who may decide a proposal").
    pub decider: Decider,
    /// The person, the events' actor.
    pub actor: &'a PartyProxy,
    /// A rejection's coded reason.
    pub reason: Option<&'a DvCodedText>,
    /// The instant of the decision.
    pub now: &'a ZonedDateTime,
}

/// The proposal of `deciding` with the target the engine decides it on.
async fn read_proposal(
    tx: &mut PgConnection,
    deciding: &Deciding<'_>,
    recording: Recording<'_>,
) -> Result<(Stored<Proposal>, Target, State), ExecutorError> {
    let stored = store_moves::proposal(tx, deciding.proposal)
        .await
        .map_err(|error| ExecutorError::Hold(Box::new(error)))?
        .ok_or_else(|| ExecutorError::Hold(Box::new(MoveError::NotFound)))?;
    let state = State::read(tx, stored.execution_id, recording.subject).await?;
    let target = match state.task(&stored.record.target) {
        Some((task, _)) => {
            let item = phase::plan_item(&state.definition, &task.item_id)
                .ok_or(ExecutorError::NotInDefinition)?;
            Target::Task {
                item: Item::Task(state.facts(task)?),
                state: task.state.clone(),
                engine: (stored.record.kind == ProposalKind::Enable)
                    .then_some(EngineMove::Availability),
                necessity: engine_advance::necessity(item),
            }
        }
        None => Target::Scope,
    };
    Ok((stored, target, state))
}

/// Applies what a decision of `proposal` asks for, as the person's act.
async fn act<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    state: &State,
    proposal: &Proposal,
    act: Option<ProposalAct>,
    deciding: &Deciding<'_>,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let attribution = Attribution::new(EventSource::Performer, Some(deciding.actor.clone()))?;
    let moved = match act {
        None => Vec::new(),
        Some(ProposalAct::Choose(branch)) => {
            apply(
                tx,
                cdr,
                execution_id,
                Applying {
                    group: &proposal.target,
                    branch: &branch,
                    attribution,
                    kind: StructureEventKind::BranchChosen,
                    reason: None,
                    now: deciding.now,
                },
                recording,
            )
            .await?
        }
        Some(ProposalAct::Task(step)) => {
            let (task, row_version) = state
                .task(&proposal.target)
                .map(|(task, row_version)| (task.clone(), row_version))
                .ok_or(ExecutionError::Inconsistent)?;
            let confirmed = matches!(step.cause, Cause::Confirmed(_));
            let header = Header::new(deciding.now, attribution);
            let time = header.time().clone();
            let (to, event) = history::transition(
                &HistoryItem {
                    uid: task.uid.clone(),
                    item_id: task.item_id.clone(),
                    execution_number: task.execution_number,
                },
                &HistoryMove {
                    item: Item::Task(state.facts(&task)?),
                    from: &task.state,
                    verb: &step.verb,
                    cause: &step.cause,
                },
                header,
                Vec::new(),
                confirmed.then(|| proposal.uid.clone()),
            )?;
            let mut moved = task;
            // NOTE: PROC 2.0.0 draft, ITEM_EXECUTION: a task made available, started or ended keeps the time it did.
            if matches!(
                step.verb,
                TaskTransition::Enable | TaskTransition::StartEarly
            ) {
                moved.available_time = Some(Box::new(time.clone()));
            }
            if to == TaskState::Underway && moved.start_time.is_none() {
                moved.start_time = Some(Box::new(time.clone()));
            }
            if lifecycle::outcome(&to)
                .map_err(ExecutorError::State)?
                .is_terminal()
                && moved.end_time.is_none()
            {
                moved.end_time = Some(Box::new(time));
            }
            moved.state = to;
            timing::write(
                tx,
                execution_id,
                &[],
                &[(ItemExecution::from(moved.clone()), Some(row_version))],
                vec![event],
                recording,
            )
            .await?;
            vec![moved]
        }
        // NOTE: no store step proposes an exit, a trigger or a decision move, so none is pending to be applied.
        Some(ProposalAct::Scope) => return Err(ExecutionError::Inconsistent.into()),
    };
    crate::executor::after_moves(tx, cdr, execution_id, moved, deciding.now, recording).await?;
    Ok(())
}

/// Runs `confirm_move` (PROC 2.0.0 draft, "Task operations") in one
/// transaction: the proposal is `confirmed`, with its `proposal_confirmed`
/// event, and its move applied as the person's act.
///
/// # Errors
///
/// Returns [`ExecutorError::Proposal`] for a proposal that is no longer
/// pending, a person who may not decide it or a move the target's state no
/// longer allows, [`ExecutorError::Hold`] for no such proposal or a
/// concurrent decision, and another [`ExecutorError`] when a read or write
/// fails; nothing is then stored.
pub async fn confirm<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    deciding: Deciding<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let mut tx = pool.begin().await?;
    let (stored, target, state) = read_proposal(&mut tx, &deciding, recording).await?;
    let decided = proposal::confirm(
        &stored.record,
        deciding.decider,
        deciding.actor.clone(),
        &target,
        Stamp {
            sequence: 0,
            now: deciding.now,
        },
    )
    .map_err(ExecutorError::Proposal)?;
    decide(&mut tx, &stored, decided, &deciding, cdr, &state, recording).await?;
    let head = crate::history::last(&mut tx, stored.execution_id)
        .await
        .map_err(ExecutionError::from)?
        .ok_or(ExecutionError::Inconsistent)?;
    tx.commit().await?;
    Ok(head)
}

/// Runs `reject_move` in one transaction: the proposal is `rejected`, with
/// its `proposal_rejected` event, and a `data_absent` proposal settled by
/// `cancel`, or `abandon` for a required task ("Availability").
///
/// # Errors
///
/// As [`confirm`].
pub async fn reject<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    deciding: Deciding<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutorError> {
    let mut tx = pool.begin().await?;
    let (stored, target, state) = read_proposal(&mut tx, &deciding, recording).await?;
    let decided = proposal::reject(
        &stored.record,
        deciding.decider,
        deciding.actor.clone(),
        deciding.reason.cloned(),
        &target,
        Stamp {
            sequence: 0,
            now: deciding.now,
        },
    )
    .map_err(ExecutorError::Proposal)?;
    decide(&mut tx, &stored, decided, &deciding, cdr, &state, recording).await?;
    let head = crate::history::last(&mut tx, stored.execution_id)
        .await
        .map_err(ExecutionError::from)?
        .ok_or(ExecutionError::Inconsistent)?;
    tx.commit().await?;
    Ok(head)
}

/// Stores the decision `decided` of `stored` under its row version and
/// applies what it asks for.
async fn decide<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    stored: &Stored<Proposal>,
    decided: Decided,
    deciding: &Deciding<'_>,
    cdr: &C,
    state: &State,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    store_moves::decide(
        tx,
        &decided.proposal,
        stored.row_version,
        recording,
        vec![Pending::new(ExecutionEvent::from(decided.event))?],
    )
    .await
    .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    act(
        tx,
        cdr,
        state,
        &stored.record,
        decided.act,
        deciding,
        recording,
    )
    .await
}
