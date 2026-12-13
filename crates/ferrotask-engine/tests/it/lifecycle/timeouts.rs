// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Timeouts, the cancellation of a started dispatch, and a started plan's terminal status.

use super::*;

#[test]
fn a_timeout_ends_a_dispatch_waiting_for_its_callback_at_once_by_its_outcome() {
    for from in [TaskState::Underway, TaskState::Suspended] {
        for (verb, timeout, to) in [
            (
                TaskTransition::Abandon,
                TimeoutOutcome::Abandon,
                TaskState::Abandoned,
            ),
            (
                TaskTransition::Fail,
                TimeoutOutcome::Fail,
                TaskState::Failed,
            ),
        ] {
            let cause = Cause::Engine(EngineMove::Timeout(timeout));
            assert_eq!(Ok(to), transition(SYSTEM, &from, &verb, &cause), "{from:?}");
            assert!(sends_cancellation(&from, &cause), "{from:?}");
        }
    }
}

#[test]
fn a_timeout_ends_only_by_its_own_outcome() {
    let got = transition(
        SYSTEM,
        &TaskState::Underway,
        &TaskTransition::Fail,
        &Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Abandon)),
    );
    assert!(matches!(got, Err(Refusal::NotAdmitted { .. })), "{got:?}");
    let notify = Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Notify));
    for verb in &VERBS {
        assert!(
            transition(SYSTEM, &TaskState::Underway, verb, &notify).is_err(),
            "{verb:?}"
        );
    }
}

#[test]
fn a_timeout_ends_a_persons_started_task_only_through_a_hold() {
    for from in [TaskState::Underway, TaskState::Suspended] {
        let got = transition(
            PERSON,
            &from,
            &TaskTransition::Abandon,
            &Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Abandon)),
        );
        assert!(
            matches!(
                got,
                Err(Refusal::Never {
                    rule: NeverRule::MovesStartedWork,
                    ..
                })
            ),
            "{from:?} {got:?}"
        );
    }
}

#[test]
fn only_an_engine_end_of_a_started_dispatch_sends_a_cancellation() {
    let wait = Cause::Engine(EngineMove::CallbackWaitEnded);
    assert!(sends_cancellation(&TaskState::Underway, &wait));
    assert!(sends_cancellation(&TaskState::Suspended, &wait));
    let timeout = Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Abandon));
    assert!(!sends_cancellation(&TaskState::Available, &timeout));
    assert!(!sends_cancellation(&TaskState::Planned, &timeout));
    for cause in [
        Cause::Performer,
        Cause::Callback(CallbackOutcome::Failed),
        Cause::Engine(EngineMove::HoldEnded(TaskTransition::Cancel)),
        Cause::Engine(EngineMove::CallFailed),
        Cause::Confirmed(EngineMove::CallbackWaitEnded),
    ] {
        assert!(
            !sends_cancellation(&TaskState::Underway, &cause),
            "{cause:?}"
        );
    }
}

#[test]
fn a_started_plan_moves_its_task_by_its_terminal_status() {
    for (status, verb, to) in [
        (
            ExecutionStatus::Completed,
            TaskTransition::Finish,
            TaskState::Completed,
        ),
        (
            ExecutionStatus::Cancelled,
            TaskTransition::Cancel,
            TaskState::Cancelled,
        ),
        (
            ExecutionStatus::Abandoned,
            TaskTransition::Abandon,
            TaskState::Abandoned,
        ),
        (
            ExecutionStatus::Failed,
            TaskTransition::Fail,
            TaskState::Failed,
        ),
    ] {
        let cause = Cause::Engine(EngineMove::StartedPlanEnded(status));
        assert_eq!(
            Ok(to),
            transition(SYSTEM, &TaskState::Underway, &verb, &cause)
        );
    }
}
