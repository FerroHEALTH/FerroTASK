// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The gate and relative timing of a waiting task, read again.
//!
//! PROC 2.0.0 draft, "Timing and events": a task's start gate, the timers
//! its relative timing derives, and the wake of each target it waits on.

use super::{conditions, ended, live_scope, mark, marks, timers_of, write};
use std::collections::BTreeMap;

use ferrotask_engine::arm::related::Window;
use ferrotask_engine::arm::retime::{self, Target, Waiting};
use ferrotask_engine::arm::{self, Gate, Slot, Timer};
use ferrotask_engine::history::{Attribution, Pending};
use ferrotask_engine::lifecycle::{self};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::executor::ExecutorError;
use crate::scope::ScopeId;
use crate::timer::{self, NewTimer};
use crate::transition::Recording;
use crate::unit::{State, Unit};

/// Reads the relative timing and the gate of the task `uid` again at `now`
/// and enables it when the gate is open, as `attribution` causes; returns
/// the task as the enable left it.
///
/// A task that is open and no longer `planned` has its `before_*`
/// relations checked once instead.
pub(super) async fn gate(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    uid: &HierObjectId,
    attribution: Attribution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Option<TaskExecution>, ExecutorError> {
    let state = tx.state(execution_id, recording.keys()).await?;
    // NOTE: PROC 2.0.0 draft, "Aggregate state", Suspending an execution: while the execution is
    // suspended the engine enables nothing.
    if state.work_plan.record.status != ExecutionStatus::Active {
        return Ok(None);
    }
    let Some((task, row_version)) = state.task(uid) else {
        return Ok(None);
    };
    if ended(&task.state)? {
        return Ok(None);
    }
    let specs = state.specs(&task.plan_execution, &task.item_id);
    let start = specs.and_then(|specs| specs.start);
    // Only a start or a planned task's earliest start can retime or open the gate.
    if start.is_none() && (task.earliest_start.is_none() || task.state != TaskState::Planned) {
        return Ok(None);
    }
    let Some(scope) = live_scope(tx, execution_id, uid).await? else {
        return Ok(None);
    };
    let earliest = task
        .earliest_start
        .as_deref()
        .map(arm::instant)
        .transpose()?;
    let mut record = task.clone();
    let mut events = Vec::new();
    let retimed_window = match start {
        Some(start) => {
            retimed(
                tx,
                &state,
                (task, start, scope),
                now,
                &mut record,
                &mut events,
            )
            .await?
        }
        None => None,
    };
    let window = match (retimed_window, earliest) {
        (Some(Window::Checked) | None, Some(earliest)) if task.state == TaskState::Planned => {
            Some(Window::Bounds {
                earliest_start: Some(earliest),
                due_time: None,
            })
        }
        (Some(window), _) => Some(window),
        (None, _) => None,
    };
    let enabled = match window {
        Some(window) if task.state == TaskState::Planned => {
            let occurred = marks(tx, scope, "start").await?;
            let gate = Gate {
                start,
                occurred: &occurred,
                preconditions: true,
                window,
            };
            // NOTE: PROC 2.0.0 draft, "Availability": only True satisfies a precondition, read once the rest of the gate is open.
            let open = gate.open(now.timestamp())
                && match start {
                    Some(start) => {
                        Box::pin(conditions::preconditions(
                            tx, &state, task, start, now, recording,
                        ))
                        .await?
                            == conditions::Gated::Open
                    }
                    None => true,
                };
            if open {
                let (enabled, event) = arm::enable(&record, state.facts(task)?, attribution, now)?;
                events.push(event);
                record = enabled.clone();
                Some(enabled)
            } else {
                None
            }
        }
        _ => None,
    };
    if !events.is_empty() {
        write(
            tx,
            execution_id,
            &[],
            &[(ItemExecution::from(record), Some(row_version))],
            events,
            recording,
        )
        .await?;
    }
    Ok(enabled)
}

/// Reads the relative timing of the open task `task` with `start` in
/// `scope` again at `now`: a `planned` task takes its new window into
/// `record` with the timer that wakes it, any other has its `before_*`
/// relations checked once. Returns the window of a `planned` task.
async fn retimed(
    tx: &mut PgConnection,
    state: &State,
    (task, start, scope): (&TaskExecution, &StartSpec, ScopeId),
    now: &ZonedDateTime,
    record: &mut TaskExecution,
    events: &mut Vec<Pending>,
) -> Result<Option<Window>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let targets = targets(tx, state, task).await?;
    let target = |id: &str| targets.get(id).copied();
    let timeout_due = timers_of(tx, execution_id, &task.uid)
        .await?
        .into_iter()
        .find(|timer| timer.slot == Slot::Timeout)
        .map(|timer| timer.due);
    let mut checked = marks(tx, scope, "related").await?;
    let before = checked.clone();
    let waiting = Waiting {
        task,
        start,
        timeout_due,
    };
    let window = if task.state == TaskState::Planned {
        let retimed = retime::retime(waiting, &target, &mut checked, state.timeline()?, now)?;
        events.extend(retimed.events);
        *record = retimed.task;
        if let Some(wake) = retimed.wake {
            wake_at(tx, execution_id, scope, &task.uid, wake).await?;
        }
        Some(retimed.window)
    } else {
        events.extend(retime::check(
            waiting,
            &target,
            &mut checked,
            state.timeline()?,
            now,
        )?);
        None
    };
    for index in checked.difference(&before) {
        mark(tx, execution_id, scope, &format!("related/{index}")).await?;
    }
    Ok(window)
}

/// What is known of the latest execution of each item of `task`'s task
/// plan execution, by item id.
async fn targets(
    tx: &mut PgConnection,
    state: &State,
    task: &TaskExecution,
) -> Result<BTreeMap<String, Target>, ExecutorError> {
    let mut latest: BTreeMap<&str, &TaskExecution> = BTreeMap::new();
    for (other, _) in state.tasks() {
        if other.plan_execution != task.plan_execution {
            continue;
        }
        let entry = latest.entry(other.item_id.as_str()).or_insert(other);
        if other.execution_number > entry.execution_number {
            *entry = other;
        }
    }
    let mut targets = BTreeMap::new();
    for (item_id, other) in latest {
        let timers = timers_of(tx, state.work_plan.execution_id, &other.uid).await?;
        let earliest = other
            .earliest_start
            .as_deref()
            .map(arm::instant)
            .transpose()?;
        let planned = state
            .specs(&other.plan_execution, item_id)
            .and_then(|specs| retime::planned_start(&specs, &timers, earliest));
        targets.insert(item_id.to_owned(), Target::of(other, planned)?);
    }
    Ok(targets)
}

/// Arms the timer that wakes the task `uid` at its `earliest_start`, in
/// place of one that has not fired.
async fn wake_at(
    tx: &mut PgConnection,
    execution_id: Uuid,
    scope: ScopeId,
    uid: &HierObjectId,
    wake: Timer,
) -> Result<(), ExecutorError> {
    let kind = wake.slot.to_string();
    let key = wake.key(uid);
    sqlx::query(
        "UPDATE timer SET disarmed_at = clock_timestamp() \
         WHERE idempotency_key = $1 AND fired_at IS NULL AND claimed_at IS NULL \
           AND disarmed_at IS NULL \
           AND due_at <> timestamptz 'epoch' + $2 * interval '1 microsecond'",
    )
    .bind(&key)
    .bind(wake.due.as_microsecond())
    .execute(&mut *tx)
    .await?;
    timer::arm(
        tx,
        &NewTimer {
            execution_id,
            scope,
            kind: &kind,
            due_at: wake.due,
            rule: None,
            idempotency_key: &key,
        },
    )
    .await
    .map_err(ExecutorError::Timer)?;
    Ok(())
}

/// Reads the gate of every open task of the task plan execution
/// `plan_execution` again, and returns the tasks it enabled.
pub(super) async fn regate(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    plan_execution: &HierObjectId,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let state = tx.state(execution_id, recording.keys()).await?;
    let waiting: Vec<HierObjectId> = state
        .tasks()
        .filter(|(task, _)| &task.plan_execution == plan_execution)
        .filter(|(task, _)| {
            lifecycle::outcome(&task.state).is_ok_and(|outcome| !outcome.is_terminal())
        })
        .map(|(task, _)| task.uid.clone())
        .collect();
    let mut enabled = Vec::new();
    for uid in waiting {
        if let Some(task) = gate(
            tx,
            execution_id,
            &uid,
            Attribution::system(),
            now,
            recording,
        )
        .await?
        {
            enabled.push(task);
        }
    }
    Ok(enabled)
}
