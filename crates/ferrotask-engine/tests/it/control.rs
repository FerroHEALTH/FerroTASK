// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `suspend_execution`, `resume_execution` and `mark_execution_in_error` of
//! the PROC 2.0.0 draft ("Execution operations"; "Aggregate state",
//! Suspending an execution; "Entered in error"), one case per rule and per
//! refusal.

use crate::fixture::{at, caller, execution, open, plan, task, uid};
use ferrotask_engine::control::{self, ControlError, Records};
use ferrotask_engine::execution::{Act, Caller, Source, Work};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;

fn group(n: u32, state: TaskState) -> GroupExecution {
    GroupExecution {
        uid: uid(n),
        plan_execution: uid(800),
        item_id: format!("group{n}"),
        execution_number: 1,
        iteration: None,
        parent: None,
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
        state,
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        chosen_branch: None,
        added_items: None,
    }
}

fn act<'a>(caller: &'a Caller, at: &'a Iso8601DateTime) -> Act<'a> {
    Act {
        caller,
        at,
        reason: None,
    }
}

/// The verb, from state and to state of each task transition event, in order.
fn moves(events: &[ExecutionEvent]) -> Vec<(HierObjectId, TaskTransition, TaskState, TaskState)> {
    events
        .iter()
        .filter_map(|event| match event {
            ExecutionEvent::TaskTransitionEvent(event) => {
                let TaskTransitionEvent::TaskTransitionEvent(data) = event.as_ref() else {
                    return None;
                };
                Some((
                    data.item_execution.clone(),
                    data.transition.clone().unwrap(),
                    data.from_state.clone().unwrap(),
                    data.to_state.clone(),
                ))
            }
            _ => None,
        })
        .collect()
}

/// The target and the from and to status of each status event, in order.
fn statuses(events: &[ExecutionEvent]) -> Vec<(HierObjectId, ExecutionStatus, ExecutionStatus)> {
    events
        .iter()
        .filter_map(|event| match event {
            ExecutionEvent::ExecutionStatusEvent(event) => {
                let ExecutionStatusEvent::ExecutionStatusEvent(data) = event.as_ref() else {
                    return None;
                };
                assert_eq!(data.source, EventSource::Performer);
                assert!(data.actor.is_some(), "the caller is the actor");
                Some((
                    data.target.clone(),
                    data.from_status.clone().unwrap(),
                    data.to_status.clone(),
                ))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn suspend_suspends_a_persons_underway_task_and_leaves_system_work_underway() {
    let (caller, at) = (caller(Source::Performer), at());
    let person = task(1, "draw", TaskState::Underway);
    let waiting = task(2, "lab", TaskState::Underway);
    let deciding = task(3, "score", TaskState::Underway);
    let offered = task(4, "review", TaskState::Available);
    let tasks = [
        open(&person, Work::Person),
        open(&waiting, Work::Dispatch),
        open(&deciding, Work::Decision),
        open(&offered, Work::Person),
    ];
    let changed = control::suspend(
        &execution(ExecutionStatus::Active),
        &tasks,
        &act(&caller, &at),
    )
    .unwrap();
    assert_eq!(changed.execution.status, ExecutionStatus::Suspended);
    assert_eq!(changed.tasks.len(), 1);
    assert_eq!(changed.tasks[0].uid, uid(1));
    assert_eq!(changed.tasks[0].state, TaskState::Suspended);
    assert_eq!(
        moves(&changed.events),
        vec![(
            uid(1),
            TaskTransition::Suspend,
            TaskState::Underway,
            TaskState::Suspended
        )]
    );
    assert_eq!(
        statuses(&changed.events),
        vec![(
            uid(700),
            ExecutionStatus::Active,
            ExecutionStatus::Suspended
        )]
    );
}

#[test]
fn suspend_refuses_an_execution_that_is_not_active() {
    let (caller, at) = (caller(Source::Performer), at());
    for status in [
        ExecutionStatus::Planned,
        ExecutionStatus::Suspended,
        ExecutionStatus::Completed,
    ] {
        assert_eq!(
            control::suspend(&execution(status.clone()), &[], &act(&caller, &at)),
            Err(ControlError::NotActive(status))
        );
    }
}

#[test]
fn resume_resumes_only_the_suspended_tasks_given() {
    let (caller, at) = (caller(Source::Performer), at());
    let still = task(1, "draw", TaskState::Suspended);
    let ended = task(2, "review", TaskState::Cancelled);
    let tasks = [open(&still, Work::Person), open(&ended, Work::Person)];
    let changed = control::resume(
        &execution(ExecutionStatus::Suspended),
        &tasks,
        &act(&caller, &at),
    )
    .unwrap();
    assert_eq!(changed.execution.status, ExecutionStatus::Active);
    assert_eq!(
        moves(&changed.events),
        vec![(
            uid(1),
            TaskTransition::Resume,
            TaskState::Suspended,
            TaskState::Underway
        )]
    );
    assert_eq!(changed.tasks.len(), 1);
}

#[test]
fn resume_refuses_an_execution_that_is_not_suspended() {
    let (caller, at) = (caller(Source::Performer), at());
    assert_eq!(
        control::resume(&execution(ExecutionStatus::Active), &[], &act(&caller, &at)),
        Err(ControlError::NotSuspended(ExecutionStatus::Active))
    );
}

#[test]
fn mark_in_error_moves_every_open_record_and_keeps_the_ended_ones() {
    let (caller, at) = (caller(Source::Performer), at());
    let open_task = task(1, "draw", TaskState::Underway);
    let done = task(2, "review", TaskState::Completed);
    let tasks = [open(&open_task, Work::Person), open(&done, Work::Person)];
    let groups = [
        group(900, TaskState::Underway),
        group(901, TaskState::Completed),
    ];
    let plans = [
        plan(800, ExecutionStatus::Active),
        plan(801, ExecutionStatus::Completed),
    ];
    let execution = execution(ExecutionStatus::Active);
    let changed = control::mark_in_error(
        Records {
            execution: &execution,
            plans: &plans,
            groups: &groups,
            tasks: &tasks,
        },
        true,
        &act(&caller, &at),
    )
    .unwrap();
    assert_eq!(changed.execution.status, ExecutionStatus::EnteredInError);
    assert_eq!(
        moves(&changed.events),
        vec![
            (
                uid(1),
                TaskTransition::MarkInError,
                TaskState::Underway,
                TaskState::EnteredInError
            ),
            (
                uid(900),
                TaskTransition::MarkInError,
                TaskState::Underway,
                TaskState::EnteredInError
            ),
        ]
    );
    assert_eq!(
        statuses(&changed.events),
        vec![
            (
                uid(800),
                ExecutionStatus::Active,
                ExecutionStatus::EnteredInError
            ),
            (
                uid(700),
                ExecutionStatus::Active,
                ExecutionStatus::EnteredInError
            ),
        ]
    );
    assert_eq!(changed.tasks.len(), 1);
    assert_eq!(changed.groups.len(), 1);
    assert_eq!(changed.plans.len(), 1);
    assert!(changed.execution.termination_time.is_some());
}

#[test]
fn mark_in_error_marks_an_ended_execution() {
    let (caller, at) = (caller(Source::Performer), at());
    let execution = execution(ExecutionStatus::Completed);
    let changed = control::mark_in_error(
        Records {
            execution: &execution,
            plans: &[],
            groups: &[],
            tasks: &[],
        },
        true,
        &act(&caller, &at),
    )
    .unwrap();
    assert_eq!(
        statuses(&changed.events),
        vec![(
            uid(700),
            ExecutionStatus::Completed,
            ExecutionStatus::EnteredInError
        )]
    );
}

#[test]
fn mark_in_error_refuses_a_caller_without_the_right_and_a_second_marking() {
    let (caller, at) = (caller(Source::Performer), at());
    let active = execution(ExecutionStatus::Active);
    let records = |execution| Records {
        execution,
        plans: &[],
        groups: &[],
        tasks: &[],
    };
    assert_eq!(
        control::mark_in_error(records(&active), false, &act(&caller, &at)),
        Err(ControlError::NoRightToCorrect)
    );
    let marked = execution(ExecutionStatus::EnteredInError);
    assert_eq!(
        control::mark_in_error(records(&marked), true, &act(&caller, &at)),
        Err(ControlError::InError)
    );
}
