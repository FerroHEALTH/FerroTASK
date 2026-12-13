// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The conditions an open item waits on, evaluated at run time (PROC 2.0.0
//! draft, "Availability", `EXIT_SPEC`, `STATE_TRIGGER` and "Engine moves,
//! confirmation and the never-list").
//!
//! [`evaluate`] reads, for every open item of an active execution, its
//! exit condition and each state trigger among its start and exit events,
//! over the values in its scope ([`ferrotask_engine::condition::armed`]):
//! a true exit condition ends the item's scope, and a trigger that occurs
//! marks its start event or ends the scope. A move derived from patient
//! data takes effect at once or becomes a `PROPOSAL` as its spec's
//! `confirmation` says; a pending proposal whose basis no longer gives the
//! move, or whose target ended, is withdrawn. [`preconditions`] is the
//! same rule for `start.preconditions`, which the gate reads: an enable,
//! or a `data_absent` proposal for a precondition over data not recorded.
//! A trigger's last value is kept in its scope's `occurrence` rows, so
//! `becomes_true` occurs on a change alone. No specification governs the
//! store: our own design.

use ferrotask_engine::condition::armed::{
    self, Basis, Evaluation, Preconditions, Triggered, Verdict,
};
use ferrotask_engine::history::Attribution;
use ferrotask_engine::lifecycle::{EngineMove, Item};
use ferrotask_engine::moves::Stamp;
use ferrotask_engine::moves::confirmation::{self, Effect};
use ferrotask_engine::moves::proposal::{self, Candidate, Prior, Target, Withdrawal};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::confirmation_policy::ConfirmationPolicy;
use openehr_proc::draft::proc_2_0::definition::plan_event::PlanEvent;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::state_trigger::StateTrigger;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use sqlx::PgConnection;
use uuid::Uuid;

use ferrotask_engine::arm::Specs;

use super::{Record, ended, exit_item, live_scope, mark, occurred, open_records, read_by, regate};
use crate::execution::{self, ExecutionError};
use crate::executor::{ExecutorError, minter};
use crate::moves as store_moves;
use crate::scope::ScopeId;
use crate::transition::Recording;
use crate::unit::{State, Unit};

/// Where a state trigger sits among an item's events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Among {
    /// `start.events[index]`.
    Start(usize),
    /// `exit.events[index]`.
    Exit(usize),
}

impl Among {
    /// The trigger's attribute path within its holder.
    fn path(self) -> String {
        match self {
            Self::Start(index) => format!("start/events/{index}"),
            Self::Exit(index) => format!("exit/events/{index}"),
        }
    }

    fn slot(self) -> String {
        match self {
            Self::Start(index) => format!("start/{index}"),
            Self::Exit(index) => format!("exit/{index}"),
        }
    }
}

/// The values the item `record` reads.
fn values_of<'v>(
    state: &State,
    record: &Record,
    stored: &'v [ContextValue],
) -> Vec<&'v ContextValue> {
    let parent = match record {
        Record::Plan(..) => None,
        Record::Group(group, _) => Some(&group.uid),
        Record::Task(task) => task.parent.as_ref(),
    };
    read_by(state, parent, stored)
}

/// Evaluates the exit conditions and state triggers of every open item of
/// `execution_id` that read `variable`, or every one when `variable` is
/// `None`, and returns the tasks their moves moved.
///
/// While the execution is suspended nothing is evaluated ("Aggregate
/// state", Suspending an execution).
///
/// # Errors
///
/// Returns [`ExecutorError::Condition`] for a condition that cannot be
/// evaluated, and another [`ExecutorError`] for a step the engine refuses
/// or a read or write that fails; the caller rolls `tx` back.
pub(crate) async fn evaluate(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    variable: Option<&str>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    withdraw_ended(tx, execution_id, now, recording).await?;
    // NOTE: PROC 2.0.0 draft, "Task priority": evaluated at creation and again whenever a variable it reads changes.
    super::priority::evaluate(tx, execution_id, variable, now, recording).await?;
    let mut moved = Vec::new();
    let state = tx.state(execution_id, recording.keys()).await?;
    if !any_armed(&state.definition) || state.work_plan.record.status != ExecutionStatus::Active {
        return Ok(moved);
    }
    let records: Vec<HierObjectId> = open_records(&state)?
        .iter()
        .map(|record| record.uid().clone())
        .collect();
    for uid in records {
        moved.extend(item(tx, execution_id, &uid, variable, now, recording).await?);
    }
    Ok(moved)
}

/// Evaluates the exit condition and state triggers of the open item `uid`.
async fn item(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    uid: &HierObjectId,
    variable: Option<&str>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let state = tx.state(execution_id, recording.keys()).await?;
    if state.work_plan.record.status != ExecutionStatus::Active {
        return Ok(Vec::new());
    }
    let Some(record) = state.record(execution::uuid(uid)?) else {
        return Ok(Vec::new());
    };
    if !open(&record)? {
        return Ok(Vec::new());
    }
    let Some((holder, specs)) = state.specs_of(record.held()) else {
        return Ok(Vec::new());
    };
    let Some(scope) = live_scope(tx, execution_id, uid).await? else {
        return Ok(Vec::new());
    };
    let stored = execution::values(tx, execution_id, recording.subject).await?;
    let values = values_of(&state, &record, &stored);
    if let Some(exit) = specs.exit
        && exit.condition.is_some()
        && reads(&state, exit.condition.as_deref(), variable)?
    {
        let Some(verdict) = armed::exit_condition(&state.definition, exit, &values)
            .map_err(|error| ExecutorError::Condition(Box::new(error)))?
        else {
            return Ok(Vec::new());
        };
        let applied = decide(
            tx,
            &state,
            Move {
                target: uid,
                kind: ProposalKind::Exit,
                source: format!("{holder}/exit/condition"),
                policy: exit
                    .confirmation
                    .as_ref()
                    .unwrap_or(&ConfirmationPolicy::Required),
            },
            verdict.verdict,
            &verdict.basis,
            now,
            recording,
        )
        .await?;
        if applied {
            // NOTE: PROC 2.0.0 draft, EXIT_SPEC: a condition whose becoming True triggers the exit, recorded as the engine's own move.
            return exit_item(
                tx,
                &state,
                &record,
                exit_index(exit),
                None,
                (Attribution::system(), None),
                now,
                recording,
            )
            .await;
        }
    }
    triggers(
        tx,
        &state,
        (&record, holder, specs, scope),
        &values,
        variable,
        now,
        recording,
    )
    .await
}

/// The state triggers among the start and exit events of `record`, each
/// evaluated by its edge; the first that occurs and takes effect at once
/// lets its event occur.
async fn triggers(
    tx: &mut Unit<'_>,
    state: &State,
    (record, holder, specs, scope): (&Record, &str, Specs<'_>, ScopeId),
    values: &[&ContextValue],
    variable: Option<&str>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let uid = record.uid();
    let mut any_true = false;
    for (among, trigger) in state_triggers(record, specs) {
        let policy = match among {
            Among::Start(_) => specs.start.map(|start| start.confirmation.as_ref()),
            Among::Exit(_) => specs.exit.map(|exit| exit.confirmation.as_ref()),
        }
        .ok_or(ExecutorError::NotInDefinition)?
        .unwrap_or(&ConfirmationPolicy::Required);
        let slot = among.slot();
        if occurred(tx, scope, &slot).await? {
            continue;
        }
        let armed_mark = format!("trigger/{slot}");
        let true_mark = format!("trigger-true/{slot}");
        let seen = occurred(tx, scope, &armed_mark).await?;
        if seen && !reads(state, Some(&trigger.condition), variable)? {
            any_true |= occurred(tx, scope, &true_mark).await?;
            continue;
        }
        let when = if seen {
            Evaluation::Since {
                was_true: occurred(tx, scope, &true_mark).await?,
            }
        } else {
            Evaluation::Arming
        };
        let Verdict {
            verdict: Triggered { occurs, is_true },
            basis,
        } = armed::trigger(&state.definition, trigger, values, when)
            .map_err(|error| ExecutorError::Trigger(Box::new(error)))?;
        mark(tx, execution_id, scope, &armed_mark).await?;
        if is_true {
            mark(tx, execution_id, scope, &true_mark).await?;
        } else {
            unmark(tx, scope, &true_mark).await?;
        }
        any_true |= is_true;
        if !occurs {
            continue;
        }
        let applied = decide(
            tx,
            state,
            Move {
                target: uid,
                kind: ProposalKind::Trigger,
                source: format!("{holder}/{}", among.path()),
                policy,
            },
            true,
            &basis,
            now,
            recording,
        )
        .await?;
        if applied {
            return occur(tx, state, record, among, None, now, recording).await;
        }
    }
    if !any_true {
        // NOTE: PROC 2.0.0 draft, PROPOSAL: a pending proposal whose condition no longer holds is withdrawn.
        withdraw(
            tx,
            state,
            uid,
            &ProposalKind::Trigger,
            Withdrawal::BasisGone,
            now,
            recording,
        )
        .await?;
    }
    Ok(Vec::new())
}

/// Applies the confirmed `proposal` of kind `exit` or `trigger` as the act
/// of the person `attribution` names, and returns the tasks it moved
/// (`confirm_move`).
///
/// An exit ends its item's scope. A trigger lets occur each state trigger
/// of its item whose condition is `True` when the person confirms: the
/// draft's `PROPOSAL` names the move by its kind and target alone.
///
/// # Errors
///
/// Returns [`ExecutionError::Inconsistent`] for a proposal of another
/// kind, or one whose target names no item with that move, and another
/// [`ExecutorError`] for a step the engine refuses or a read or write that
/// fails.
pub(crate) async fn confirmed(
    tx: &mut Unit<'_>,
    proposal: &Proposal,
    attribution: Attribution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = execution::uuid(&proposal.work_plan_execution)?;
    let state = tx.state(execution_id, recording.keys()).await?;
    let record = state
        .record(execution::uuid(&proposal.target)?)
        .ok_or(ExecutionError::Inconsistent)?;
    let (_, specs) = state
        .specs_of(record.held())
        .ok_or(ExecutorError::NotInDefinition)?;
    let confirmed = (attribution, proposal.uid.clone());
    match proposal.kind {
        ProposalKind::Exit => {
            let exit = specs.exit.ok_or(ExecutionError::Inconsistent)?;
            exit_item(
                tx,
                &state,
                &record,
                exit_index(exit),
                None,
                (confirmed.0, Some(confirmed.1)),
                now,
                recording,
            )
            .await
        }
        ProposalKind::Trigger => {
            let stored = execution::values(tx, execution_id, recording.subject).await?;
            let values = values_of(&state, &record, &stored);
            let mut moved = Vec::new();
            for (among, trigger) in state_triggers(&record, specs) {
                let verdict = armed::trigger(
                    &state.definition,
                    trigger,
                    &values,
                    Evaluation::Since { was_true: false },
                )
                .map_err(|error| ExecutorError::Trigger(Box::new(error)))?;
                if verdict.verdict.is_true {
                    moved.extend(
                        occur(
                            tx,
                            &state,
                            &record,
                            among,
                            Some(confirmed.clone()),
                            now,
                            recording,
                        )
                        .await?,
                    );
                }
            }
            Ok(moved)
        }
        _ => Err(ExecutionError::Inconsistent.into()),
    }
}

/// The state triggers among the start events of a `planned` task and the
/// exit events of `record`.
fn state_triggers<'s>(record: &Record, specs: Specs<'s>) -> Vec<(Among, &'s StateTrigger)> {
    let mut found = Vec::new();
    if let (Some(start), Record::Task(task)) = (specs.start, record)
        && task.state == TaskState::Planned
    {
        for (index, event) in start.events.iter().flatten().enumerate() {
            if let PlanEvent::StateTrigger(trigger) = event {
                found.push((Among::Start(index), trigger));
            }
        }
    }
    if let Some(exit) = specs.exit {
        for (index, event) in exit.events.iter().flatten().enumerate() {
            if let PlanEvent::StateTrigger(trigger) = event {
                found.push((Among::Exit(index), trigger));
            }
        }
    }
    found
}

/// Lets the state trigger at `among` of `record` occur: a start event is
/// marked in the task's scope, and an exit event ends the item's scope.
/// `confirmed` names the person and proposal of a confirmed trigger.
async fn occur(
    tx: &mut Unit<'_>,
    state: &State,
    record: &Record,
    among: Among,
    confirmed: Option<(Attribution, HierObjectId)>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let (attribution, proposal) = match confirmed {
        Some((attribution, proposal)) => (attribution, Some(proposal)),
        None => (Attribution::new(EventSource::StateTrigger, None)?, None),
    };
    match among {
        Among::Start(_) => {
            if let Some(scope) = live_scope(tx, execution_id, record.uid()).await? {
                mark(tx, execution_id, scope, &among.slot()).await?;
            }
            match record {
                Record::Task(task) => {
                    regate(tx, execution_id, &task.plan_execution, now, recording).await
                }
                _ => Ok(Vec::new()),
            }
        }
        Among::Exit(index) => {
            exit_item(
                tx,
                state,
                record,
                index,
                None,
                (attribution, proposal),
                now,
                recording,
            )
            .await
        }
    }
}

/// The index an exit condition's marks use: one past its events.
fn exit_index(exit: &openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec) -> usize {
    exit.events.as_ref().map_or(0, Vec::len)
}

/// Whether `record` is open.
fn open(record: &Record) -> Result<bool, ExecutorError> {
    Ok(match record {
        Record::Plan(plan, _) => matches!(
            plan.status,
            ExecutionStatus::Active | ExecutionStatus::Suspended
        ),
        Record::Group(group, _) => !ended(&group.state)?,
        Record::Task(task) => !ended(&task.state)?,
    })
}

/// Whether `condition` reads `variable`; every condition does when
/// `variable` is `None`.
fn reads(
    state: &State,
    condition: Option<
        &openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression,
    >,
    variable: Option<&str>,
) -> Result<bool, ExecutorError> {
    match (condition, variable) {
        (None, _) => Ok(false),
        (Some(_), None) => Ok(true),
        (Some(condition), Some(variable)) => armed::reads(&state.definition, condition, variable)
            .map_err(|error| ExecutorError::Condition(Box::new(error))),
    }
}

async fn unmark(tx: &mut PgConnection, scope: ScopeId, mark: &str) -> Result<(), ExecutorError> {
    sqlx::query("DELETE FROM occurrence WHERE scope_id = $1 AND mark = $2")
        .bind(scope.0)
        .bind(mark)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// One engine move a condition gives.
struct Move<'a> {
    target: &'a HierObjectId,
    kind: ProposalKind,
    source: String,
    policy: &'a ConfirmationPolicy,
}

/// Decides the move `step` when the condition gives it (`gives`): returns
/// `true` when it takes effect at once, after proposing it when the
/// confirmation rule asks for that; withdraws a pending proposal of the
/// move when the condition no longer gives it.
async fn decide(
    tx: &mut Unit<'_>,
    state: &State,
    step: Move<'_>,
    gives: bool,
    basis: &Basis,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<bool, ExecutorError> {
    if !gives {
        withdraw(
            tx,
            state,
            step.target,
            &step.kind,
            Withdrawal::BasisGone,
            now,
            recording,
        )
        .await?;
        return Ok(false);
    }
    let effect = confirmation::effect(step.policy, basis.origin)
        .map_err(|error| ExecutorError::Confirmation(Box::new(error)))?;
    match effect {
        Effect::AtOnce => Ok(true),
        Effect::Propose => {
            propose(
                tx,
                state,
                Proposing {
                    target: step.target,
                    kind: step.kind,
                    source: step.source,
                    transition: None,
                    task: None,
                    basis,
                },
                now,
                recording,
            )
            .await?;
            Ok(false)
        }
    }
}

/// A proposal to make.
struct Proposing<'a> {
    target: &'a HierObjectId,
    kind: ProposalKind,
    source: String,
    transition: Option<TaskTransition>,
    /// The target task's facts and state, for a move of a task.
    task: Option<(Item, TaskState, ferrotask_engine::lifecycle::Necessity)>,
    basis: &'a Basis,
}

/// Proposes a move unless one is pending or the same move was rejected and
/// no variable of its basis changed since.
async fn propose(
    tx: &mut PgConnection,
    state: &State,
    proposing: Proposing<'_>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let prior = prior(
        tx,
        execution_id,
        (proposing.target, &proposing.kind, None),
        &proposing.basis.variables,
        recording,
    )
    .await?;
    if matches!(prior, Prior::Pending | Prior::RejectedBasisUnchanged) {
        return Ok(());
    }
    let target = match proposing.task {
        Some((item, task_state, necessity)) => Target::Task {
            item,
            state: task_state,
            engine: (proposing.kind == ProposalKind::Enable).then_some(EngineMove::Availability),
            necessity,
        },
        None => Target::Scope,
    };
    let made = proposal::propose(
        Candidate {
            uid: minter()?(),
            work_plan_execution: state.work_plan.record.uid.clone(),
            target: proposing.target.clone(),
            kind: proposing.kind,
            source: proposing.source,
            transition: proposing.transition,
            branch_id: None,
            priority: None,
            basis: proposing.basis.variables.clone(),
        },
        &target,
        prior,
        Stamp { sequence: 0, now },
    )
    .map_err(ExecutorError::Proposal)?;
    store_moves::propose(
        tx,
        execution_id,
        &made.proposal,
        recording,
        vec![made.event],
    )
    .await
    .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    Ok(())
}

/// The latest earlier proposal of `kind` on `target`, for the branch
/// `branch` of a choice: pending, rejected with a variable of its `basis`
/// changed since, or rejected with none changed.
///
/// # Errors
///
/// Returns an [`ExecutorError`] when a read fails.
pub(crate) async fn prior(
    tx: &mut PgConnection,
    execution_id: Uuid,
    (target, kind, branch): (&HierObjectId, &ProposalKind, Option<&str>),
    basis: &[String],
    recording: Recording<'_>,
) -> Result<Prior, ExecutorError> {
    let latest: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT proposal_state, record -> 'decided_time' ->> 'value' FROM proposal \
         WHERE execution_id = $1 AND target = $2 AND record ->> 'kind' = $3 \
         AND ($4::text IS NULL OR record ->> 'branch_id' = $4) \
         ORDER BY record -> 'created_time' ->> 'value' DESC, proposal_id DESC LIMIT 1",
    )
    .bind(execution_id)
    .bind(target.value())
    .bind(kind.as_str())
    .bind(branch)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((proposal_state, decided)) = latest else {
        return Ok(Prior::None);
    };
    match proposal_state.as_str() {
        "pending" => Ok(Prior::Pending),
        "rejected" => {
            let decided = decided.unwrap_or_default();
            let values = execution::values(tx, execution_id, recording.subject).await?;
            // NOTE: PROC 2.0.0 draft, PROPOSAL: a rejected proposal is not made again until a variable of its basis changes.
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

/// Withdraws each pending proposal of `kind` on `target` for `why`.
pub(super) async fn withdraw(
    tx: &mut Unit<'_>,
    state: &State,
    target: &HierObjectId,
    kind: &ProposalKind,
    why: Withdrawal,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let pending = store_moves::pending(tx, state.work_plan.execution_id, target.value())
        .await
        .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    for stored in pending {
        if &stored.record.kind != kind {
            continue;
        }
        end(tx, &stored.record, stored.row_version, why, now, recording).await?;
    }
    Ok(())
}

/// Withdraws `proposal` at row version `expected` for `why`.
async fn end(
    tx: &mut Unit<'_>,
    proposal: &Proposal,
    expected: i64,
    why: Withdrawal,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let withdrawn = proposal::withdraw(proposal, why, Stamp { sequence: 0, now })
        .map_err(ExecutorError::Proposal)?;
    store_moves::decide(
        tx,
        &withdrawn.proposal,
        expected,
        recording,
        vec![withdrawn.event],
    )
    .await
    .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    Ok(())
}

/// Withdraws every pending proposal of `execution_id` whose target ended
/// (`PROPOSAL`: "or when its target ends").
async fn withdraw_ended(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let targets: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT target FROM proposal \
         WHERE execution_id = $1 AND proposal_state = 'pending' ORDER BY target",
    )
    .bind(execution_id)
    .fetch_all(&mut **tx)
    .await?;
    if targets.is_empty() {
        return Ok(());
    }
    let state = tx.state(execution_id, recording.keys()).await?;
    for target in targets {
        let uid: Uuid = target.parse().map_err(|source| ExecutionError::Uid {
            uid: target.clone(),
            source,
        })?;
        let gone = match state.record(uid) {
            None => true,
            Some(record) => !open(&record)?,
        };
        if !gone {
            continue;
        }
        let pending = store_moves::pending(tx, execution_id, &target)
            .await
            .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
        for stored in pending {
            end(
                tx,
                &stored.record,
                stored.row_version,
                Withdrawal::TargetEnded,
                now,
                recording,
            )
            .await?;
        }
    }
    Ok(())
}

/// What the gate reads of a task's `start.preconditions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Gated {
    /// The preconditions let the task be enabled now.
    Open,
    /// The task waits: a precondition is not true, or the enable or the
    /// data it lacks is proposed.
    Closed,
}

/// Evaluates the `start.preconditions` of the `planned` task `task` when
/// the rest of its gate is open, and returns whether they let it be
/// enabled now ("Availability").
///
/// True preconditions enable it at once, or propose the enable when the
/// confirmation rule asks for that; absent-driven ones raise a
/// `data_absent` proposal; false and unknown ones wait, withdrawing a
/// pending proposal of either kind.
pub(super) async fn preconditions(
    tx: &mut Unit<'_>,
    state: &State,
    task: &TaskExecution,
    start: &StartSpec,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Gated, ExecutorError> {
    let stored = execution::values(tx, state.work_plan.execution_id, recording.subject).await?;
    let values = read_by(state, task.parent.as_ref(), &stored);
    let Some(verdict) = armed::preconditions(&state.definition, start, &values)
        .map_err(|error| ExecutorError::Condition(Box::new(error)))?
    else {
        return Ok(Gated::Open);
    };
    let facts = state.facts(task)?;
    let item = phase_item(state, task)?;
    let proposing = |kind: ProposalKind, transition: Option<TaskTransition>| Proposing {
        target: &task.uid,
        kind,
        source: format!("{}/start/preconditions", task.item_id),
        transition,
        task: Some((Item::Task(facts), task.state.clone(), item)),
        basis: &verdict.basis,
    };
    match verdict.verdict {
        Preconditions::Wait => {
            for kind in [ProposalKind::Enable, ProposalKind::DataAbsent] {
                withdraw(
                    tx,
                    state,
                    &task.uid,
                    &kind,
                    Withdrawal::BasisGone,
                    now,
                    recording,
                )
                .await?;
            }
            Ok(Gated::Closed)
        }
        Preconditions::DataAbsent => {
            withdraw(
                tx,
                state,
                &task.uid,
                &ProposalKind::Enable,
                Withdrawal::BasisGone,
                now,
                recording,
            )
            .await?;
            // NOTE: PROC 2.0.0 draft, "Availability": an absent-driven precondition raises a data_absent proposal on the task.
            propose(
                tx,
                state,
                proposing(ProposalKind::DataAbsent, None),
                now,
                recording,
            )
            .await?;
            Ok(Gated::Closed)
        }
        Preconditions::Hold => {
            // NOTE: PROC 2.0.0 draft, "Availability": a data_absent proposal is withdrawn if the data is recorded and the condition becomes true first.
            withdraw(
                tx,
                state,
                &task.uid,
                &ProposalKind::DataAbsent,
                Withdrawal::BasisGone,
                now,
                recording,
            )
            .await?;
            let effect = confirmation::effect(
                start
                    .confirmation
                    .as_ref()
                    .unwrap_or(&ConfirmationPolicy::Required),
                verdict.basis.origin,
            )
            .map_err(|error| ExecutorError::Confirmation(Box::new(error)))?;
            match effect {
                Effect::AtOnce => Ok(Gated::Open),
                Effect::Propose => {
                    propose(
                        tx,
                        state,
                        proposing(ProposalKind::Enable, Some(TaskTransition::Enable)),
                        now,
                        recording,
                    )
                    .await?;
                    Ok(Gated::Closed)
                }
            }
        }
    }
}

/// Whether the task `task` is required.
fn phase_item(
    state: &State,
    task: &TaskExecution,
) -> Result<ferrotask_engine::lifecycle::Necessity, ExecutorError> {
    let item = ferrotask_engine::phase::plan_item(&state.definition, &task.item_id)
        .ok_or(ExecutorError::NotInDefinition)?;
    Ok(ferrotask_engine::advance::necessity(item))
}

/// The task plan executions of `state` with a `planned` task whose
/// preconditions read `variable`, or every active one when `variable` is
/// `None`, whose gates a change reads again.
///
/// # Errors
///
/// Returns [`ExecutorError::Condition`] for a precondition that does not
/// compile.
pub(crate) fn gated_by(
    state: &State,
    variable: Option<&str>,
) -> Result<Vec<HierObjectId>, ExecutorError> {
    let mut plans: Vec<HierObjectId> = Vec::new();
    for plan in &state.plans {
        if plan.record.status != ExecutionStatus::Active {
            continue;
        }
        let mut waits = variable.is_none();
        for (task, _) in state.tasks() {
            if waits {
                break;
            }
            if task.plan_execution != plan.record.uid || task.state != TaskState::Planned {
                continue;
            }
            let Some(start) = state
                .specs(&task.plan_execution, &task.item_id)
                .and_then(|specs| specs.start)
            else {
                continue;
            };
            for member in start.preconditions.iter().flatten() {
                if reads(state, Some(member), variable)? {
                    waits = true;
                    break;
                }
            }
        }
        if waits {
            plans.push(plan.record.uid.clone());
        }
    }
    Ok(plans)
}

/// Whether `definition` arms any condition: a precondition, an exit
/// condition or a state trigger, so an execution that arms none is not
/// evaluated for them.
pub(crate) fn any_armed(definition: &WorkPlan) -> bool {
    any_item(definition, armed_in)
}

/// Whether the specs of a plan of `definition`, or of an item within one,
/// are `wanted`.
pub(crate) fn any_item(definition: &WorkPlan, wanted: fn(Specs<'_>) -> bool) -> bool {
    definition
        .plans
        .iter()
        .any(|plan| wanted(Specs::of_plan(plan)) || wanted(Specs::of_group(&plan.body)))
        || any_plan_item(definition, |item| wanted(Specs::of(item)))
}

/// Whether a member of a task plan's body of `definition`, at any depth and
/// a discretionary item included, is `wanted`.
pub(crate) fn any_plan_item(definition: &WorkPlan, wanted: impl Fn(&PlanItem) -> bool) -> bool {
    fn members(group: &TaskGroup, wanted: &dyn Fn(&PlanItem) -> bool) -> bool {
        group
            .members
            .iter()
            .chain(
                group
                    .discretionary_items
                    .iter()
                    .flatten()
                    .map(|discretionary| &*discretionary.item),
            )
            .any(|member| within(member, wanted))
    }
    fn within(item: &PlanItem, wanted: &dyn Fn(&PlanItem) -> bool) -> bool {
        wanted(item)
            || match item {
                PlanItem::TaskGroup(group) => members(group, wanted),
                PlanItem::ChoiceGroup(choice) => choice
                    .branches
                    .iter()
                    .any(|branch| within(&branch.body, wanted)),
                _ => false,
            }
    }
    definition
        .plans
        .iter()
        .any(|plan| members(&plan.body, &wanted))
}

/// Whether `specs` arm a condition.
fn armed_in(specs: Specs<'_>) -> bool {
    let trigger = |events: Option<&Vec<PlanEvent>>| {
        events
            .into_iter()
            .flatten()
            .any(|event| matches!(event, PlanEvent::StateTrigger(_)))
    };
    specs.start.is_some_and(|start| {
        start
            .preconditions
            .as_ref()
            .is_some_and(|list| !list.is_empty())
            || trigger(start.events.as_ref())
    }) || specs
        .exit
        .is_some_and(|exit| exit.condition.is_some() || trigger(exit.events.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::Among;

    #[test]
    fn a_trigger_is_marked_by_the_slot_of_its_event() {
        assert_eq!("start/2", Among::Start(2).slot());
        assert_eq!("exit/0", Among::Exit(0).slot());
    }
}
