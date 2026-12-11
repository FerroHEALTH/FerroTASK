// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A dispatch task read with its task definition (PROC 2.0.0 draft,
//! `DISPATCH_TASK`, `HAND_OFF_TASK`, `EXTERNAL_REQUEST_TASK`,
//! `SYSTEM_REQUEST_TASK` and `TASK.commits_to_ehr ()`).

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::call::Call;
use openehr_proc::draft::proc_2_0::definition::dispatch_task::DispatchTask;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCall;
use openehr_proc::draft::proc_2_0::definition::task_action::TaskAction;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;

use super::{Dispatchable, Start, Target};
use crate::lifecycle::Commits;

/// A dispatch task whose resolved attributes break an invariant of the
/// draft.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ResolveError {
    /// Neither the task nor its definition sets `blocking`
    /// (`Inv_blocking_resolved`).
    #[error("neither the task nor its definition sets blocking")]
    BlockingUnresolved,
    /// A callback timeout on a task that is not blocking
    /// (`Inv_timeout_blocking`).
    #[error("a callback timeout on a task that is not blocking")]
    TimeoutNotBlocking,
    /// A hand-off names both or neither of its targets (`Inv_one_target`).
    #[error("a hand-off names both or neither of target_plan and target_definition")]
    NotOneTarget,
    /// An external request with no `request_kind`
    /// (`Inv_request_kind_resolved`).
    #[error("neither the request nor its definition sets request_kind")]
    RequestKindUnresolved,
    /// A system request with no call (`Inv_call_resolved`).
    #[error("neither the system request nor its definition sets call")]
    CallUnresolved,
    /// A system request whose call is a `DECISION_CALL` or a `QUERY_CALL`
    /// (`Inv_not_decision`, `TASK_DEFINITION.Inv_call_kind`).
    #[error("a system request's call is not a system call")]
    NotASystemCall,
}

/// Reads `task`, refining the task definition `definition` when it has one,
/// for the task execution `task_execution`.
///
/// # Errors
///
/// Returns a [`ResolveError`] for an attribute neither the task nor its
/// definition sets, or a combination the draft's invariants refuse.
pub fn resolve(
    task: &DispatchTask,
    definition: Option<&TaskDefinition>,
    task_execution: &HierObjectId,
) -> Result<Dispatchable, ResolveError> {
    let (blocking, callback_timeout, capture) = match task {
        DispatchTask::HandOffTask(task) => (task.blocking, &task.callback_timeout, &task.capture),
        DispatchTask::ExternalRequestTask(task) => {
            (task.blocking, &task.callback_timeout, &task.capture)
        }
        DispatchTask::SystemRequestTask(task) => {
            (task.blocking, &task.callback_timeout, &task.capture)
        }
    };
    let blocking = blocking
        .or_else(|| definition.and_then(|definition| definition.blocking))
        .ok_or(ResolveError::BlockingUnresolved)?;
    if callback_timeout.is_some() && !blocking {
        return Err(ResolveError::TimeoutNotBlocking);
    }
    let entry_action = definition.is_some_and(|definition| {
        matches!(
            definition.action.as_deref(),
            Some(TaskAction::EntryAction(_))
        )
    });
    let defined_capture = definition.is_some_and(|definition| definition.capture.is_some());
    let commits = if capture.is_some() || defined_capture || entry_action {
        Commits::ToEhr
    } else {
        Commits::NotToEhr
    };
    let target = target(task, definition, task_execution)?;
    Ok(Dispatchable {
        blocking,
        callback_timeout: callback_timeout.as_deref().cloned(),
        commits,
        target,
    })
}

/// Reads what the task sends.
fn target(
    task: &DispatchTask,
    definition: Option<&TaskDefinition>,
    task_execution: &HierObjectId,
) -> Result<Target, ResolveError> {
    match task {
        DispatchTask::HandOffTask(hand_off) => {
            let start = match (&hand_off.target_plan, &hand_off.target_definition) {
                (Some(plan), None) => Start::Plan(plan.clone()),
                (None, Some(definition)) => Start::WorkPlan {
                    definition: definition.clone(),
                    part_of: task_execution.clone(),
                },
                _ => return Err(ResolveError::NotOneTarget),
            };
            Ok(Target::HandOff {
                start,
                to: hand_off.to.clone().map(Box::new),
            })
        }
        DispatchTask::ExternalRequestTask(request) => {
            let request_kind = request
                .request_kind
                .as_deref()
                .or_else(|| definition.and_then(|definition| definition.request_kind.as_deref()))
                .ok_or(ResolveError::RequestKindUnresolved)?;
            Ok(Target::ExternalRequest {
                request_kind: Box::new(request_kind.clone()),
                recipient: request.recipient.clone().map(Box::new),
                order: request.order.clone(),
            })
        }
        DispatchTask::SystemRequestTask(request) => {
            let call = match request.call.as_deref() {
                Some(SystemCall::SystemCall(call)) => call,
                Some(SystemCall::DecisionCall(_)) => return Err(ResolveError::NotASystemCall),
                None => match definition.and_then(|definition| definition.call.as_deref()) {
                    Some(Call::SystemCall(SystemCall::SystemCall(call))) => call,
                    Some(_) => return Err(ResolveError::NotASystemCall),
                    None => return Err(ResolveError::CallUnresolved),
                },
            };
            Ok(Target::SystemRequest {
                call: Box::new(call.clone()),
            })
        }
    }
}
