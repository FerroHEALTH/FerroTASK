// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! New executions of an item beside a terminal one: where a retry's goes
//! (PROC 2.0.0 draft, "Retry"), and the execution the engine creates for a
//! required item a person marked `entered_in_error` while its group is open
//! ("Entered in error"). No specification governs the reads: our own design.

use ferrotask_engine::execution::{self as execution_ops, Attempt};
use ferrotask_engine::history::Pending;
use ferrotask_engine::lifecycle::Enclosing;
use ferrotask_engine::phase;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Write};
use crate::executor::{ExecutorError, item_parts, open_or_ended};
use crate::seal::{SubjectKey, random_id};
use crate::transition::Recording;
use crate::unit::Unit;

/// Where a new execution of `old`'s item goes: the status of its work plan
/// execution, whether its enclosing group or plan is open, whether a later
/// execution already retries it, and the next execution number.
pub(crate) struct RetryPlace {
    pub(crate) status: ExecutionStatus,
    pub(crate) enclosing: Enclosing,
    pub(crate) attempt: Attempt,
    pub(crate) number: i32,
}

/// Reads in `tx` where a new execution of `old`'s item goes.
pub(crate) async fn retry_place(
    tx: &mut PgConnection,
    execution_id: Uuid,
    old: &TaskExecution,
    key: Option<&SubjectKey>,
) -> Result<RetryPlace, ExecutorError> {
    let work_plan = execution::work_plan(tx, execution_id, key).await?;
    let items = execution::items(tx, execution_id, key).await?;
    let heads: Vec<_> = items.iter().map(|item| item_parts(&item.record)).collect();
    let enclosing = if let Some(parent) = &old.parent {
        let state = heads
            .iter()
            .find(|head| head.0 == parent)
            .map(|head| head.3)
            .ok_or(ExecutionError::Inconsistent)?;
        open_or_ended(state)?
    } else {
        let plans = execution::plans(tx, execution_id).await?;
        plan_enclosing(plans.iter().map(|plan| &plan.record), old)?
    };
    let attempt = if heads.iter().any(|head| head.4 == Some(&old.uid)) {
        Attempt::Retried
    } else {
        Attempt::Latest
    };
    let number = heads
        .iter()
        .filter(|head| head.1 == &old.plan_execution && head.2 == old.item_id)
        .map(|head| head.5)
        .max()
        .unwrap_or(old.execution_number)
        .checked_add(1)
        .ok_or(ExecutionError::Inconsistent)?;
    Ok(RetryPlace {
        status: work_plan.record.status,
        enclosing,
        attempt,
        number,
    })
}

/// Creates again in `tx` the item of `task`, which a person marked
/// `entered_in_error`, when the item is required and its group is open,
/// and returns the new execution (PROC 2.0.0 draft, "Entered in error").
///
/// # Errors
///
/// Returns an [`ExecutorError`] when the records cannot be read or
/// written, or the definition does not hold the item.
pub(crate) async fn recreate_in_error(
    unit: &mut Unit<'_>,
    execution_id: Uuid,
    task: &TaskExecution,
    now: &jiff::ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Option<TaskExecution>, ExecutorError> {
    let state = unit.state(execution_id, recording.subject).await?;
    let item =
        phase::plan_item(&state.definition, &task.item_id).ok_or(ExecutorError::NotInDefinition)?;
    if state
        .tasks()
        .any(|(other, _)| other.retry_of.as_ref() == Some(&task.uid))
    {
        return Ok(None);
    }
    let enclosing = if let Some(parent) = &task.parent {
        let (group, _) = state.group(parent).ok_or(ExecutionError::Inconsistent)?;
        open_or_ended(&group.state)?
    } else {
        plan_enclosing(state.plans.iter().map(|plan| &plan.record), task)?
    };
    let number = state
        .tasks()
        .filter(|(other, _)| {
            other.plan_execution == task.plan_execution && other.item_id == task.item_id
        })
        .map(|(other, _)| other.execution_number)
        .max()
        .unwrap_or(task.execution_number)
        .checked_add(1)
        .ok_or(ExecutionError::Inconsistent)?;
    let at = Iso8601DateTime {
        value: now.timestamp().to_string(),
    };
    let Some(made) = execution_ops::recreate(&execution_ops::Recreate {
        old: task,
        execution: &state.work_plan.record.status,
        required: ferrotask_engine::advance::necessity(item),
        enclosing,
        number,
        uid: random_id().map_err(ExecutorError::Mint)?.into(),
        at: &at,
    })?
    else {
        return Ok(None);
    };
    let record = ItemExecution::from(made.execution.clone());
    unit.write(
        execution_id,
        &Change {
            items: vec![Write::New(&record)],
            ..Change::default()
        },
        vec![Pending::new(ExecutionEvent::from(
            TaskTransitionEvent::from(made.event),
        ))?],
        recording,
    )
    .await?;
    Ok(Some(made.execution))
}

/// Whether the task plan execution `task` sits in, among `plans`, is open.
fn plan_enclosing<'a>(
    mut plans: impl Iterator<Item = &'a TaskPlanExecution>,
    task: &TaskExecution,
) -> Result<Enclosing, ExecutionError> {
    let plan = plans
        .find(|plan| plan.uid == task.plan_execution)
        .ok_or(ExecutionError::Inconsistent)?;
    Ok(
        if matches!(
            plan.status,
            ExecutionStatus::Planned | ExecutionStatus::Active | ExecutionStatus::Suspended
        ) {
            Enclosing::Open
        } else {
            Enclosing::Ended
        },
    )
}
