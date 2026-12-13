// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The callbacks that move a dispatch task, and those the table refuses.

use super::*;

#[test]
fn callbacks_move_a_dispatch_task_by_their_verb() {
    let cases = [
        (TaskState::Underway, CallbackOutcome::Accepted, None),
        (TaskState::Suspended, CallbackOutcome::Accepted, None),
        (TaskState::Underway, CallbackOutcome::InProgress, None),
        (
            TaskState::Suspended,
            CallbackOutcome::InProgress,
            Some((TaskTransition::Resume, TaskState::Underway)),
        ),
        (
            TaskState::Underway,
            CallbackOutcome::Suspended,
            Some((TaskTransition::Suspend, TaskState::Suspended)),
        ),
        (
            TaskState::Underway,
            CallbackOutcome::Completed,
            Some((TaskTransition::Finish, TaskState::Completed)),
        ),
        (
            TaskState::Underway,
            CallbackOutcome::Failed,
            Some((TaskTransition::Fail, TaskState::Failed)),
        ),
        (
            TaskState::Suspended,
            CallbackOutcome::Rejected,
            Some((TaskTransition::Fail, TaskState::Failed)),
        ),
    ];
    for (from, outcome, expected) in cases {
        assert_eq!(
            Ok(expected),
            callback(SYSTEM, &from, &outcome),
            "{from:?} {outcome:?}"
        );
    }
}

#[test]
fn a_callback_with_no_verb_in_the_state_is_refused() {
    for (from, outcome) in [
        (TaskState::Available, CallbackOutcome::Accepted),
        (TaskState::Completed, CallbackOutcome::Accepted),
        (
            TaskState::Underway,
            CallbackOutcome::Other("received".to_owned()),
        ),
    ] {
        assert_eq!(
            Err(Refusal::CallbackNotApplicable {
                from: from.clone(),
                outcome: outcome.clone()
            }),
            callback(SYSTEM, &from, &outcome)
        );
    }
}

#[test]
fn a_callback_on_a_terminal_task_is_refused_by_the_table() {
    assert_eq!(
        Err(Refusal::NoTransition {
            from: TaskState::Completed,
            verb: TaskTransition::Finish
        }),
        callback(SYSTEM, &TaskState::Completed, &CallbackOutcome::Completed)
    );
    assert_eq!(
        Err(Refusal::NoTransition {
            from: TaskState::Suspended,
            verb: TaskTransition::Finish
        }),
        callback(SYSTEM, &TaskState::Suspended, &CallbackOutcome::Completed)
    );
}

#[test]
fn a_terminal_state_never_moves_but_to_entered_in_error() {
    for state in [
        TaskState::Completed,
        TaskState::Cancelled,
        TaskState::Abandoned,
        TaskState::Failed,
        TaskState::EnteredInError,
    ] {
        assert!(outcome(&state).expect("a state").is_terminal());
        for verb in VERBS.iter().filter(|v| **v != TaskTransition::MarkInError) {
            for cause in every_cause() {
                assert!(transition(SYSTEM, &state, verb, &cause).is_err());
            }
        }
    }
}
