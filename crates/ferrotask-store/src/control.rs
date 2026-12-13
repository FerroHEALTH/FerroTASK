// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `suspend_execution`, `resume_execution` and `mark_execution_in_error`
//! through the store.
//!
//! Each is one transaction over the execution's records with the history
//! events [`ferrotask_engine::control`] returns (`docs/architecture.md`
//! sections 7.5 and 7.8).
//!
//! A suspension records the tasks it suspended in `suspension`, and the
//! resumption resumes exactly those still suspended, then lets the engine
//! do what it held back: it enables each reached task whose gate is open,
//! reaches the next member of each open group and evaluates each deferred
//! `until_condition` once. The scheduler claims no timer of a suspended
//! execution, so a timer that fell due meanwhile fires once it resumes.
//! Marking an execution in error leaves every scope of it, which disarms
//! its timers. No specification governs the store: our own design.

use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::control::{self, Changed, Records};
use ferrotask_engine::execution::{Act, OpenTask};
use ferrotask_engine::phase::Place;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use sqlx::PgPool;
use uuid::Uuid;

use crate::execution::{self, ExecutionError};
use crate::executor::{
    Classify, ExecutorError, instant, leave_scopes, open_tasks, pending, release_hold,
};
use crate::history;
use crate::transition::Recording;
use crate::unit::{State, Unit};

/// Writes `changed` over `state`, mapping a concurrent change to
/// [`ExecutorError::Conflict`], and returns the sequence of its status event.
async fn write(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    state: &State,
    changed: &Changed,
    recording: Recording<'_>,
) -> Result<i64, ExecutorError> {
    let tasks = changed.tasks.iter().cloned().map(ItemExecution::from);
    let items: Vec<_> = tasks
        .chain(changed.groups.iter().cloned().map(ItemExecution::from))
        .collect();
    let events = pending(changed.events.clone())?;
    let back = history::from_end(&events, |event| {
        history::moves_status_of(event, execution_id)
    })?;
    let change = state.change(&changed.execution, &changed.plans, &items);
    match tx.write(execution_id, &change, events, recording).await {
        Ok(head) => Ok(head.seq.saturating_sub(back)),
        Err(ExecutorError::Execution(ExecutionError::Conflict)) => Err(ExecutorError::Conflict {
            expected: state.work_plan.row_version,
        }),
        Err(error) => Err(error),
    }
}

/// Runs `suspend_execution` on the `active` execution `execution_id`.
/// Returns the sequence of its `EXECUTION_STATUS_EVENT`.
///
/// Each underway task a person works is suspended, recorded in
/// `suspension`, and each group enclosing one takes its aggregate state.
///
/// # Errors
///
/// Returns [`ExecutorError::Control`] for an execution that is not
/// `active`, [`ExecutorError::Conflict`] when a concurrent change commits
/// first, and another [`ExecutorError`] when a read or write fails.
pub async fn suspend<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    execution_id: Uuid,
    classify: Classify<'_>,
    act: Act<'_>,
    recording: Recording<'_>,
) -> Result<i64, ExecutorError> {
    let now = instant(act.at)?;
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let state = unit.state(execution_id, recording.subject).await?;
    let open = open_tasks(&state, classify)?;
    let changed = control::suspend(&state.work_plan.record, &open, &act)?;
    let status = write(&mut unit, execution_id, &state, &changed, recording).await?;
    for task in &changed.tasks {
        sqlx::query("INSERT INTO suspension (execution_id, item_execution_id) VALUES ($1, $2)")
            .bind(execution_id)
            .bind(execution::uuid(&task.uid)?)
            .execute(&mut *unit)
            .await?;
    }
    // NOTE: PROC 2.0.0 draft, "Aggregate state", Suspending an execution: the groups take their aggregate state and the engine reaches, enables and exits nothing.
    for task in &changed.tasks {
        crate::advance::after(
            &mut unit,
            cdr,
            execution_id,
            Place {
                plan_execution: &task.plan_execution,
                parent: task.parent.as_ref(),
            },
            &now,
            recording,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(status)
}

/// Runs `resume_execution` on the `suspended` execution `execution_id`.
/// Returns the sequence of its `EXECUTION_STATUS_EVENT`.
///
/// The tasks the suspension suspended that are still `suspended` are
/// resumed, and then the engine evaluates once what the suspension held
/// back. A reach it makes resolves its focus and
/// parallel instances through `cdr`, the port acting for FerroTASK's
/// service identity.
///
/// # Errors
///
/// Returns [`ExecutorError::Control`] for an execution that is not
/// `suspended`, [`ExecutorError::Conflict`] when a concurrent change
/// commits first, and another [`ExecutorError`] when a read or write
/// fails.
pub async fn resume<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    execution_id: Uuid,
    classify: Classify<'_>,
    act: Act<'_>,
    recording: Recording<'_>,
) -> Result<i64, ExecutorError> {
    let now = instant(act.at)?;
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let state = unit.state(execution_id, recording.subject).await?;
    let recorded: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM suspension WHERE execution_id = $1 RETURNING item_execution_id",
    )
    .bind(execution_id)
    .fetch_all(&mut *unit)
    .await?;
    let open = open_tasks(&state, classify)?;
    let suspended: Vec<OpenTask<'_>> = open
        .into_iter()
        .filter(|task| {
            execution::uuid(&task.execution.uid).is_ok_and(|uid| recorded.contains(&uid))
        })
        .collect();
    let changed = control::resume(&state.work_plan.record, &suspended, &act)?;
    let status = write(&mut unit, execution_id, &state, &changed, recording).await?;
    crate::executor::after_moves(
        &mut unit,
        cdr,
        execution_id,
        changed.tasks.clone(),
        &now,
        recording,
    )
    .await?;
    crate::timing::wake(&mut unit, cdr, execution_id, &now, recording).await?;
    tx.commit().await?;
    Ok(status)
}

/// Runs `mark_execution_in_error` on `execution_id` for a caller who
/// `may_correct` records.
/// Returns the sequence of its `EXECUTION_STATUS_EVENT`.
///
/// The execution and every open record in it take `entered_in_error`, an
/// open hold on a task it moved is released, and every scope of the
/// execution is left, which disarms its timers ("Entered in error").
///
/// # Errors
///
/// Returns [`ExecutorError::Control`] for a caller without the right to
/// correct records or an execution already entered in error,
/// [`ExecutorError::Conflict`] when a concurrent change commits first,
/// and another [`ExecutorError`] when a read or write fails.
pub async fn mark_in_error(
    pool: &PgPool,
    execution_id: Uuid,
    classify: Classify<'_>,
    may_correct: bool,
    act: Act<'_>,
    recording: Recording<'_>,
) -> Result<i64, ExecutorError> {
    let now = instant(act.at)?;
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let state = unit.state(execution_id, recording.subject).await?;
    let open = open_tasks(&state, classify)?;
    let plans = state.plan_records();
    let group_records: Vec<GroupExecution> =
        state.groups().map(|(group, _)| group.clone()).collect();
    let changed = control::mark_in_error(
        Records {
            execution: &state.work_plan.record,
            plans: &plans,
            groups: &group_records,
            tasks: &open,
        },
        may_correct,
        &act,
    )?;
    let status = write(&mut unit, execution_id, &state, &changed, recording).await?;
    for task in &changed.tasks {
        release_hold(&mut unit, execution_id, task, &now, recording).await?;
    }
    sqlx::query("DELETE FROM suspension WHERE execution_id = $1")
        .bind(execution_id)
        .execute(&mut *unit)
        .await?;
    let head = history::last(&mut unit, execution_id)
        .await
        .map_err(ExecutionError::from)?
        .ok_or(ExecutionError::Inconsistent)?;
    leave_scopes(&mut unit, execution_id, head.seq).await?;
    tx.commit().await?;
    Ok(status)
}
