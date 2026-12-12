// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The PROC 2.0.0 operations that suspend, resume or mark in error a work
//! plan execution.
//!
//! They are `suspend_execution`, `resume_execution` and
//! `mark_execution_in_error` ("Execution operations", "Aggregate state",
//! Suspending an execution, and "Entered in error").
//!
//! The module is pure, as [`crate::execution`] is: each operation reads the
//! records it changes and returns them as they become, with the history
//! events that record the change in the order they happen, for the caller
//! to write in one transaction. Every task move is checked against
//! [`crate::lifecycle`] as the caller's own act ([`Cause::Performer`]).

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::{
    TaskTransitionEvent, TaskTransitionEventData,
};

use crate::execution::{Act, OpenTask, Work, status_event};
use crate::lifecycle::{self, Cause, Item, Refusal, Task, WorkedBy};

/// A control operation the draft refuses.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ControlError {
    /// `suspend_execution` of an execution that is not `active`.
    #[error("the execution is {}, not active", .0.as_str())]
    NotActive(ExecutionStatus),
    /// `resume_execution` of an execution that is not `suspended`.
    #[error("the execution is {}, not suspended", .0.as_str())]
    NotSuspended(ExecutionStatus),
    /// `mark_execution_in_error` by a caller without the right to correct
    /// records.
    #[error("the caller lacks the right to correct records")]
    NoRightToCorrect,
    /// `mark_execution_in_error` of an execution already entered in error.
    #[error("the execution is already entered in error")]
    InError,
    /// A status is outside the `EXECUTION_STATUS` set.
    #[error("{0:?} is not an EXECUTION_STATUS")]
    NotAStatus(String),
    /// The lifecycle table refuses a move.
    #[error("item execution {}: {refusal}", .item.value())]
    Move {
        /// The item execution.
        item: HierObjectId,
        /// The refusal.
        refusal: Refusal,
    },
}

/// What an operation changed, with the events in the order they happen.
#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    /// The work plan execution.
    pub execution: WorkPlanExecution,
    /// The task plan executions that moved.
    pub plans: Vec<TaskPlanExecution>,
    /// The group executions that moved.
    pub groups: Vec<GroupExecution>,
    /// The task executions that moved.
    pub tasks: Vec<TaskExecution>,
    /// The events.
    pub events: Vec<ExecutionEvent>,
}

impl Changed {
    fn of(execution: &WorkPlanExecution) -> Self {
        Self {
            execution: execution.clone(),
            plans: Vec::new(),
            groups: Vec::new(),
            tasks: Vec::new(),
            events: Vec::new(),
        }
    }

    /// Moves the work plan execution to `to`, with its status event.
    fn status(&mut self, act: &Act<'_>, to: ExecutionStatus) {
        self.events.push(status_event(
            act,
            &self.execution.uid,
            &self.execution.status,
            &to,
            None,
        ));
        self.execution.status = to;
    }
}

/// `suspend_execution`: the `active` execution takes `suspended`.
///
/// Each `underway` task of `tasks` a person works is suspended; a dispatch that
/// waits for its callback and a decision task stay underway, so their
/// outcomes apply when they arrive ("Aggregate state", Suspending an
/// execution). [`Changed::tasks`] are the tasks the suspension suspended,
/// which the caller records for [`resume`].
///
/// # Errors
///
/// Returns [`ControlError::NotActive`] for an execution that is not
/// `active`, and [`ControlError::Move`] for a move the table refuses.
pub fn suspend(
    execution: &WorkPlanExecution,
    tasks: &[OpenTask<'_>],
    act: &Act<'_>,
) -> Result<Changed, ControlError> {
    if execution.status != ExecutionStatus::Active {
        return Err(ControlError::NotActive(execution.status.clone()));
    }
    let mut changed = Changed::of(execution);
    for open in tasks {
        if open.work == Work::Person && open.execution.state == TaskState::Underway {
            let task = moved(open, &TaskTransition::Suspend, act, &mut changed)?;
            changed.tasks.push(task);
        }
    }
    changed.status(act, ExecutionStatus::Suspended);
    Ok(changed)
}

/// `resume_execution`: the `suspended` execution takes `active`.
///
/// Each of `suspended`, the tasks the suspension suspended, that is still
/// `suspended` is resumed. The caller then fires each timer that fell due
/// and evaluates every waiting condition once ("Aggregate state",
/// Suspending an execution).
///
/// # Errors
///
/// Returns [`ControlError::NotSuspended`] for an execution that is not
/// `suspended`, and [`ControlError::Move`] for a move the table refuses.
pub fn resume(
    execution: &WorkPlanExecution,
    suspended: &[OpenTask<'_>],
    act: &Act<'_>,
) -> Result<Changed, ControlError> {
    if execution.status != ExecutionStatus::Suspended {
        return Err(ControlError::NotSuspended(execution.status.clone()));
    }
    let mut changed = Changed::of(execution);
    changed.status(act, ExecutionStatus::Active);
    for open in suspended {
        if open.execution.state == TaskState::Suspended {
            let task = moved(open, &TaskTransition::Resume, act, &mut changed)?;
            changed.tasks.push(task);
        }
    }
    Ok(changed)
}

/// The records of an execution `mark_execution_in_error` reads.
#[derive(Debug, Clone, Copy)]
pub struct Records<'a> {
    /// The work plan execution.
    pub execution: &'a WorkPlanExecution,
    /// Its task plan executions.
    pub plans: &'a [TaskPlanExecution],
    /// Its group executions.
    pub groups: &'a [GroupExecution],
    /// Its task executions, classified.
    pub tasks: &'a [OpenTask<'a>],
}

/// `mark_execution_in_error`: the execution and every open record in it
/// take `entered_in_error`.
///
/// Each event naming the caller as actor
/// ("Entered in error"). Records that have ended keep their state; the
/// caller leaves the execution's scopes, which disarms its timers.
///
/// # Errors
///
/// Returns [`ControlError::NoRightToCorrect`] when `may_correct` is false,
/// [`ControlError::InError`] for an execution already entered in error,
/// and [`ControlError::Move`] for a move the table refuses.
pub fn mark_in_error(
    records: Records<'_>,
    may_correct: bool,
    act: &Act<'_>,
) -> Result<Changed, ControlError> {
    if !may_correct {
        return Err(ControlError::NoRightToCorrect);
    }
    if let ExecutionStatus::Other(status) = &records.execution.status {
        return Err(ControlError::NotAStatus(status.clone()));
    }
    if records.execution.status == ExecutionStatus::EnteredInError {
        return Err(ControlError::InError);
    }
    let mut changed = Changed::of(records.execution);
    for open in records.tasks {
        if is_open(&open.execution.state, &open.execution.uid)? {
            let task = moved(open, &TaskTransition::MarkInError, act, &mut changed)?;
            changed.tasks.push(task);
        }
    }
    for group in records.groups {
        if is_open(&group.state, &group.uid)? {
            let to = lifecycle::transition(
                Item::Group,
                &group.state,
                &TaskTransition::MarkInError,
                &Cause::Performer,
            )
            .map_err(|refusal| ControlError::Move {
                item: group.uid.clone(),
                refusal,
            })?;
            changed.events.push(transition_event(
                act,
                Moving {
                    uid: &group.uid,
                    item_id: &group.item_id,
                    execution_number: group.execution_number,
                    from: &group.state,
                },
                &TaskTransition::MarkInError,
                &to,
            ));
            let mut group = group.clone();
            group.state = to;
            group.end_time = Some(Box::new(act.at.clone()));
            changed.groups.push(group);
        }
    }
    for plan in records.plans {
        if plan_open(&plan.status)? {
            changed.events.push(status_event(
                act,
                &plan.uid,
                &plan.status,
                &ExecutionStatus::EnteredInError,
                None,
            ));
            let mut plan = plan.clone();
            plan.status = ExecutionStatus::EnteredInError;
            plan.end_time = Some(Box::new(act.at.clone()));
            changed.plans.push(plan);
        }
    }
    changed.status(act, ExecutionStatus::EnteredInError);
    if changed.execution.termination_time.is_none() {
        changed.execution.termination_time = Some(Box::new(act.at.clone()));
    }
    Ok(changed)
}

fn is_open(state: &TaskState, uid: &HierObjectId) -> Result<bool, ControlError> {
    lifecycle::outcome(state)
        .map(|outcome| !outcome.is_terminal())
        .map_err(|refusal| ControlError::Move {
            item: uid.clone(),
            refusal,
        })
}

fn plan_open(status: &ExecutionStatus) -> Result<bool, ControlError> {
    match status {
        ExecutionStatus::Planned | ExecutionStatus::Active | ExecutionStatus::Suspended => Ok(true),
        ExecutionStatus::Completed
        | ExecutionStatus::Cancelled
        | ExecutionStatus::Abandoned
        | ExecutionStatus::Failed
        | ExecutionStatus::EnteredInError => Ok(false),
        ExecutionStatus::Other(status) => Err(ControlError::NotAStatus(status.clone())),
    }
}

/// An item execution as a move reads it.
#[derive(Clone, Copy)]
struct Moving<'a> {
    uid: &'a HierObjectId,
    item_id: &'a str,
    execution_number: i32,
    from: &'a TaskState,
}

/// Moves `task` by `verb` as the caller's act, recording its event in
/// `changed`, and returns the task as it becomes.
fn moved(
    open: &OpenTask<'_>,
    verb: &TaskTransition,
    act: &Act<'_>,
    changed: &mut Changed,
) -> Result<TaskExecution, ControlError> {
    let task = open.execution;
    let item = Item::Task(Task {
        worked_by: match open.work {
            Work::Person => WorkedBy::Person,
            Work::Dispatch | Work::SubPlan | Work::Decision => WorkedBy::System,
        },
        commits: open.commits,
    });
    let to =
        lifecycle::transition(item, &task.state, verb, &Cause::Performer).map_err(|refusal| {
            ControlError::Move {
                item: task.uid.clone(),
                refusal,
            }
        })?;
    changed.events.push(transition_event(
        act,
        Moving {
            uid: &task.uid,
            item_id: &task.item_id,
            execution_number: task.execution_number,
            from: &task.state,
        },
        verb,
        &to,
    ));
    let mut task = task.clone();
    if lifecycle::outcome(&to).is_ok_and(lifecycle::Outcome::is_terminal) {
        task.end_time = Some(Box::new(act.at.clone()));
    }
    task.state = to;
    Ok(task)
}

fn transition_event(
    act: &Act<'_>,
    moving: Moving<'_>,
    verb: &TaskTransition,
    to: &TaskState,
) -> ExecutionEvent {
    let header = act.header();
    ExecutionEvent::TaskTransitionEvent(Box::new(TaskTransitionEvent::TaskTransitionEvent(
        TaskTransitionEventData {
            sequence: 0,
            time: header.time,
            source: header.source,
            actor: header.actor,
            reason: header.reason,
            comment: None,
            item_execution: moving.uid.clone(),
            item_id: moving.item_id.to_owned(),
            execution_number: moving.execution_number,
            transition: Some(verb.clone()),
            from_state: Some(moving.from.clone()),
            to_state: to.clone(),
            entries: None,
            proposal: None,
        },
    )))
}
