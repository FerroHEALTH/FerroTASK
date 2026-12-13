// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! How the engine ends a task and an execution: the EHR tasks it never completes, holds and cancellation.

use super::*;

#[test]
fn the_engine_never_completes_a_task_that_commits_to_an_ehr() {
    let completions = [
        (
            TaskState::Available,
            TaskTransition::Complete,
            EngineMove::NonBlockingDispatch,
        ),
        (
            TaskState::Underway,
            TaskTransition::Finish,
            EngineMove::DecisionEnded(EvaluationStatus::Completed),
        ),
        (
            TaskState::Underway,
            TaskTransition::Finish,
            EngineMove::StartedPlanEnded(ExecutionStatus::Completed),
        ),
    ];
    for (from, verb, engine) in completions {
        assert_eq!(
            Ok(TaskState::Completed),
            transition(SYSTEM, &from, &verb, &Cause::Engine(engine.clone()))
        );
        let got = transition(SYSTEM_EHR, &from, &verb, &Cause::Engine(engine));
        assert!(
            matches!(
                got,
                Err(Refusal::Never {
                    rule: NeverRule::CompletesEhrTask,
                    ..
                })
            ),
            "{got:?}"
        );
    }
}

#[test]
fn a_completion_the_cdr_holds_completes_an_ehr_task_after_a_restore() {
    for (from, verb) in [
        (TaskState::Available, TaskTransition::Complete),
        (TaskState::Underway, TaskTransition::Finish),
    ] {
        assert_eq!(
            Ok(TaskState::Completed),
            transition(SYSTEM_EHR, &from, &verb, &Cause::Recovered)
        );
        assert_eq!(
            Ok(TaskState::Completed),
            transition(PERSON, &from, &verb, &Cause::Recovered)
        );
    }
    assert!(
        transition(
            PERSON,
            &TaskState::Available,
            &TaskTransition::Cancel,
            &Cause::Recovered
        )
        .is_err(),
        "a recovered completion only completes"
    );
}

#[test]
fn a_callback_from_the_party_that_did_the_work_completes_an_ehr_task() {
    assert_eq!(
        Ok(TaskState::Completed),
        transition(
            SYSTEM_EHR,
            &TaskState::Underway,
            &TaskTransition::Finish,
            &Cause::Callback(CallbackOutcome::Completed)
        )
    );
}

#[test]
fn a_person_completes_their_own_ehr_task() {
    assert_eq!(
        Ok(TaskState::Completed),
        transition(
            PERSON,
            &TaskState::Underway,
            &TaskTransition::Finish,
            &Cause::Performer
        )
    );
}

#[test]
fn the_engine_ends_a_persons_started_task_only_through_a_hold() {
    for from in [TaskState::Underway, TaskState::Suspended] {
        for verb in [
            TaskTransition::Cancel,
            TaskTransition::Abandon,
            TaskTransition::Fail,
        ] {
            assert_eq!(
                Ok(transition(SYSTEM, &from, &verb, &Cause::Performer).expect("a row")),
                transition(
                    PERSON,
                    &from,
                    &verb,
                    &Cause::Engine(EngineMove::HoldEnded(verb.clone()))
                ),
                "{from:?} {verb:?}"
            );
        }
        for (verb, engine) in [
            (TaskTransition::Cancel, EngineMove::CallbackWaitEnded),
            (
                TaskTransition::Cancel,
                EngineMove::ExecutionEnded(ExecutionStatus::Abandoned),
            ),
            (TaskTransition::Fail, EngineMove::CallFailed),
            (
                TaskTransition::Fail,
                EngineMove::DecisionEnded(EvaluationStatus::Failed),
            ),
        ] {
            let got = transition(PERSON, &from, &verb, &Cause::Engine(engine));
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
}

#[test]
fn an_ended_execution_cancels_its_open_tasks_and_abandons_none() {
    for status in [ExecutionStatus::Cancelled, ExecutionStatus::Abandoned] {
        let ended = Cause::Engine(EngineMove::ExecutionEnded(status));
        for from in [TaskState::Planned, TaskState::Available] {
            for item in [PERSON, SYSTEM] {
                assert_eq!(
                    Ok(TaskState::Cancelled),
                    transition(item, &from, &TaskTransition::Cancel, &ended),
                    "{from:?}"
                );
            }
        }
        for from in [TaskState::Underway, TaskState::Suspended] {
            assert_eq!(
                Ok(TaskState::Cancelled),
                transition(SYSTEM, &from, &TaskTransition::Cancel, &ended),
                "a started decision task, {from:?}"
            );
        }
        for from in &STATES {
            assert!(
                transition(SYSTEM, from, &TaskTransition::Abandon, &ended).is_err(),
                "{from:?}"
            );
        }
        assert!(!sends_cancellation(&TaskState::Underway, &ended));
    }
}

#[test]
fn only_a_cancel_or_abandon_ends_an_execution() {
    for status in statuses() {
        let admitted = transition(
            SYSTEM,
            &TaskState::Planned,
            &TaskTransition::Cancel,
            &Cause::Engine(EngineMove::ExecutionEnded(status.clone())),
        )
        .is_ok();
        assert_eq!(
            matches!(
                status,
                ExecutionStatus::Cancelled | ExecutionStatus::Abandoned
            ),
            admitted,
            "{status:?}"
        );
    }
}

#[test]
fn a_hold_ends_only_by_its_own_outcome() {
    let got = transition(
        PERSON,
        &TaskState::Underway,
        &TaskTransition::Cancel,
        &Cause::Engine(EngineMove::HoldEnded(TaskTransition::Abandon)),
    );
    assert!(matches!(got, Err(Refusal::NotAdmitted { .. })), "{got:?}");
}

#[test]
fn the_engine_ends_a_persons_unstarted_task_directly() {
    assert_eq!(
        Ok(TaskState::Abandoned),
        transition(
            PERSON,
            &TaskState::Available,
            &TaskTransition::Abandon,
            &Cause::Engine(EngineMove::Timeout(TimeoutOutcome::Abandon))
        )
    );
}

#[test]
fn a_confirmed_proposal_is_the_persons_act() {
    let engine = EngineMove::DecisionEnded(EvaluationStatus::Completed);
    assert_eq!(
        None,
        never(
            SYSTEM_EHR,
            &TaskState::Underway,
            &TaskTransition::Finish,
            &Cause::Confirmed(engine)
        )
    );
}
