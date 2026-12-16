// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The end of an execution: the status its plans' ends give it, and the
//! termination that records it (PROC 2.0.0 draft, `WORK_PLAN_EXECUTION`).

use crate::history::{self, Attribution, EventRefusal, Header, Pending};
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;

/// Whether a hand-off the execution started is still open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandOffs {
    /// None is open.
    Closed,
    /// One is open.
    Open,
}

/// Returns the status an execution ends in once its top-level plans end.
///
/// It is `None` while the execution is not active or suspended, while a
/// top-level plan in `plans` is open, or while a hand-off it started is
/// open ("Aggregate state", Work plan execution).
///
/// It completes when every top-level plan completed, a cancelled plan
/// counting as success as it does for a group ("Task lifecycle, States");
/// it ends `abandoned` or `failed` as the first plan in `plans` that ended
/// so. A plan in `entered_in_error` counts as if it did not exist.
#[must_use]
pub fn terminal_status(
    execution: &WorkPlanExecution,
    plans: &[TaskPlanExecution],
    hand_offs: HandOffs,
) -> Option<ExecutionStatus> {
    if !matches!(
        execution.status,
        ExecutionStatus::Active | ExecutionStatus::Suspended
    ) || hand_offs == HandOffs::Open
    {
        return None;
    }
    let top: Vec<_> = plans
        .iter()
        .filter(|plan| plan.started_by.is_none() && plan.status != ExecutionStatus::EnteredInError)
        .collect();
    if top.iter().any(|plan| {
        matches!(
            plan.status,
            ExecutionStatus::Planned
                | ExecutionStatus::Active
                | ExecutionStatus::Suspended
                | ExecutionStatus::Other(_)
        )
    }) {
        return None;
    }
    // NOTE: PROC 2.0.0 draft, "Aggregate state": a top-level plan that ended
    // cancelled counts as success, as a cancelled member does for a group.
    Some(
        top.iter()
            .find(|plan| {
                matches!(
                    plan.status,
                    ExecutionStatus::Abandoned | ExecutionStatus::Failed
                )
            })
            .map_or(ExecutionStatus::Completed, |plan| plan.status.clone()),
    )
}

/// Ends an execution whose [`terminal_status`] is `status`, at `at`, as an
/// engine move recorded with `source` `system`.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of the move's event.
pub fn terminate(
    execution: &WorkPlanExecution,
    status: ExecutionStatus,
    at: &Iso8601DateTime,
) -> Result<(WorkPlanExecution, Pending), EventRefusal> {
    let mut ended = execution.clone();
    ended.status = status;
    ended.termination_time = Some(Box::new(at.clone()));
    let event = history::changed(
        Header::at(at.clone(), Attribution::system()),
        execution,
        &ended,
    )?;
    Ok((ended, event))
}
