// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Termination by the aggregate of the top-level plans (rules E1 and E2).

use super::*;

fn top(status: ExecutionStatus) -> TaskPlanExecution {
    TaskPlanExecution {
        uid: uid(801),
        work_plan_execution: uid(700),
        plan_id: "plan0".to_owned(),
        execution_number: 1,
        started_by: None,
        performer: None,
        status,
        start_time: None,
        end_time: None,
    }
}

fn active() -> WorkPlanExecution {
    WorkPlanExecution {
        status: ExecutionStatus::Active,
        ..planned()
    }
}

#[test]
fn every_top_level_plan_completed_completes_the_execution() {
    assert_eq!(
        Some(ExecutionStatus::Completed),
        terminal_status(
            &active(),
            &[
                top(ExecutionStatus::Completed),
                top(ExecutionStatus::Cancelled)
            ],
            HandOffs::Closed
        )
    );
}

#[test]
fn a_failed_or_abandoned_top_level_plan_ends_the_execution_so() {
    for status in [ExecutionStatus::Failed, ExecutionStatus::Abandoned] {
        assert_eq!(
            Some(status.clone()),
            terminal_status(
                &active(),
                &[top(ExecutionStatus::Completed), top(status.clone())],
                HandOffs::Closed
            )
        );
    }
}

#[test]
fn an_open_plan_keeps_the_execution_running() {
    assert_eq!(
        None,
        terminal_status(
            &active(),
            &[
                top(ExecutionStatus::Completed),
                top(ExecutionStatus::Active)
            ],
            HandOffs::Closed
        )
    );
}

#[test]
fn an_open_hand_off_keeps_the_execution_running() {
    assert_eq!(
        None,
        terminal_status(
            &active(),
            &[top(ExecutionStatus::Completed)],
            HandOffs::Open
        )
    );
}

#[test]
fn a_started_plan_does_not_count() {
    let started = TaskPlanExecution {
        started_by: Some(uid(5)),
        ..top(ExecutionStatus::Active)
    };
    assert_eq!(
        Some(ExecutionStatus::Completed),
        terminal_status(
            &active(),
            &[top(ExecutionStatus::Completed), started],
            HandOffs::Closed
        )
    );
}

#[test]
fn a_planned_execution_does_not_terminate_by_aggregate() {
    assert_eq!(
        None,
        terminal_status(
            &planned(),
            &[top(ExecutionStatus::Completed)],
            HandOffs::Closed
        )
    );
}

#[test]
fn terminate_records_the_end_as_an_engine_move() {
    let (ended, event) = terminate(&active(), ExecutionStatus::Completed, &at());
    assert_eq!(ExecutionStatus::Completed, ended.status);
    assert_eq!(Some(Box::new(at())), ended.termination_time);
    let ExecutionEvent::ExecutionStatusEvent(event) = event else {
        panic!("{event:?}");
    };
    let ExecutionStatusEvent::ExecutionStatusEvent(data) = *event else {
        panic!("not a status change");
    };
    assert_eq!(EventSource::System, data.source);
    assert_eq!(None, data.actor);
    assert_eq!(Some(ExecutionStatus::Active), data.from_status);
}
