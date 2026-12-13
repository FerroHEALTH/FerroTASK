// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Retry and entered in error, and how each state counts for its group.

use super::*;

#[test]
fn retry_creates_a_new_planned_execution_of_a_failed_task() {
    for state in [
        TaskState::Cancelled,
        TaskState::Abandoned,
        TaskState::Failed,
    ] {
        assert_eq!(
            Ok(TaskState::Planned),
            retry(SYSTEM, &state, Enclosing::Open)
        );
        assert_eq!(
            Ok(TaskState::Planned),
            retry(PERSON, &state, Enclosing::Open)
        );
    }
}

#[test]
fn retry_leaves_the_old_execution_in_its_state() {
    for state in [
        TaskState::Cancelled,
        TaskState::Abandoned,
        TaskState::Failed,
    ] {
        retry(SYSTEM, &state, Enclosing::Open).expect("a retry");
        for verb in VERBS.iter().filter(|v| **v != TaskTransition::MarkInError) {
            assert!(matches!(
                transition(SYSTEM, &state, verb, &Cause::Performer),
                Err(Refusal::NoTransition { .. })
            ));
        }
    }
}

#[test]
fn retry_of_an_open_completed_or_erroneous_execution_is_refused() {
    for state in [
        TaskState::Planned,
        TaskState::Available,
        TaskState::Underway,
        TaskState::Suspended,
        TaskState::Completed,
        TaskState::EnteredInError,
        TaskState::Other("x".to_owned()),
    ] {
        assert_eq!(
            Err(RetryRefusal::NotRetriable(state.clone())),
            retry(SYSTEM, &state, Enclosing::Open)
        );
    }
}

#[test]
fn retry_in_an_ended_group_is_refused() {
    assert_eq!(
        Err(RetryRefusal::EnclosingEnded),
        retry(SYSTEM, &TaskState::Failed, Enclosing::Ended)
    );
}

#[test]
fn retry_of_a_group_execution_is_refused() {
    assert_eq!(
        Err(RetryRefusal::NotATask),
        retry(Item::Group, &TaskState::Failed, Enclosing::Open)
    );
}

#[test]
fn entered_in_error_keeps_the_record_and_counts_as_no_outcome() {
    assert_eq!(Ok(Outcome::Uncounted), outcome(&TaskState::EnteredInError));
    for verb in &VERBS {
        for cause in every_cause() {
            assert!(matches!(
                transition(SYSTEM, &TaskState::EnteredInError, verb, &cause),
                Err(Refusal::NoTransition { .. })
            ));
        }
    }
}

#[test]
fn entered_in_error_replaces_a_required_item_in_an_open_group() {
    assert_eq!(
        Some(TaskState::Planned),
        after_entered_in_error(Necessity::Required, Enclosing::Open)
    );
    assert_eq!(
        None,
        after_entered_in_error(Necessity::Optional, Enclosing::Open)
    );
    assert_eq!(
        None,
        after_entered_in_error(Necessity::Required, Enclosing::Ended)
    );
    assert_eq!(
        None,
        after_entered_in_error(Necessity::Optional, Enclosing::Ended)
    );
}

#[test]
fn each_state_counts_for_the_group_as_the_draft_says() {
    let expected = [
        Outcome::Open,
        Outcome::Open,
        Outcome::Open,
        Outcome::Open,
        Outcome::Success,
        Outcome::Success,
        Outcome::Failure,
        Outcome::Failure,
        Outcome::Uncounted,
    ];
    for (state, want) in STATES.iter().zip(expected) {
        assert_eq!(Ok(want), outcome(state), "{state:?}");
    }
}
