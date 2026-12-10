// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Table B, the `or_first_completed` row: one test per column.

use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_engine::group::decide::{Action, Evaluation, Outcome, Refusal, completion, decide};
use ferrotask_engine::group::state::state;
use ferrotask_engine::group::{Decision, Kind, Mode};
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle::{
    Abandoned, Available, Cancelled, Completed, Planned, Underway,
};

use super::{event, group, passes, resume, two};

const OR_FIRST: Kind = Kind::Parallel(Mode::OrFirstCompleted);

#[test]
fn c01_there_is_no_decision() {
    let running = two(OR_FIRST, Available, Decision::Undecided);
    assert_eq!(
        decide(&running, event(0, Trigger::Workflow)),
        Outcome::Nothing
    );
}

#[test]
fn c02_commencing_decides_nothing_and_the_other_branches_stay_available() {
    let running = two(OR_FIRST, Available, Decision::Undecided);
    assert_eq!(
        decide(&running, Action::Commence { branch: 0 }),
        Outcome::Accepted
    );
    let commenced = group(
        OR_FIRST,
        &[
            (&[Completed, Underway], true),
            (&[Available, Planned], false),
        ],
        Decision::Undecided,
    );
    assert_eq!(state(&commenced), Underway);
    assert_eq!(completion(&commenced), None);
}

#[test]
fn c03_an_override_decides_nothing() {
    let running = two(OR_FIRST, Planned, Decision::Undecided);
    assert_eq!(
        decide(
            &running,
            Action::Override {
                branch: 1,
                reason: false
            }
        ),
        Outcome::Accepted
    );
}

#[test]
fn c04_cancelling_a_first_task_lets_control_flow_go_on() {
    let running = two(OR_FIRST, Available, Decision::Undecided);
    assert_eq!(
        decide(&running, Action::CancelFirstTask { branch: 0 }),
        Outcome::Nothing
    );
}

#[test]
fn c05_there_is_no_evaluation() {
    let running = two(OR_FIRST, Available, Decision::Undecided);
    assert_eq!(
        decide(
            &running,
            Action::Evaluate {
                result: Evaluation::Match(0),
                trigger: Trigger::Workflow
            }
        ),
        Outcome::Refused(Refusal::NotApplicable)
    );
}

#[test]
fn c06_it_is_not_a_choice_group() {
    let running = two(OR_FIRST, Available, Decision::Undecided);
    assert_eq!(
        decide(
            &running,
            Action::Choose {
                branch: 0,
                reason: true
            }
        ),
        Outcome::Refused(Refusal::NotApplicable)
    );
}

#[test]
fn c07_a_resume_onto_a_branch_decides_nothing() {
    let running = two(OR_FIRST, Available, Decision::Undecided);
    assert_eq!(
        decide(&running, resume(1, Firing::NonHuman, Trigger::Workflow)),
        Outcome::Nothing
    );
    assert_eq!(
        decide(&running, resume(1, Firing::Human, Trigger::PatientData)),
        Outcome::Proposed(Some(1))
    );
}

#[test]
fn c08_a_resume_that_passes_the_group_and_its_state_with_none_commenced() {
    passes(OR_FIRST, Decision::Undecided);
    let passed = group(
        OR_FIRST,
        &[
            (&[Cancelled, Cancelled], false),
            (&[Cancelled, Cancelled], false),
        ],
        Decision::Passed,
    );
    assert_eq!(state(&passed), Cancelled);
}

#[test]
fn c09_it_has_no_timeout_of_its_own() {
    let running = two(OR_FIRST, Available, Decision::Undecided);
    assert_eq!(
        decide(&running, Action::GroupTimeout),
        Outcome::Refused(Refusal::NotApplicable)
    );
}

#[test]
fn c10_a_branch_timeout_gives_the_state_by_what_is_commenced() {
    let running = two(OR_FIRST, Planned, Decision::Undecided);
    assert_eq!(
        decide(&running, Action::BranchTimeout { branch: 0 }),
        Outcome::Nothing
    );
    let own_commenced = group(
        OR_FIRST,
        &[(&[Abandoned, Planned], true), (&[Underway, Planned], true)],
        Decision::Undecided,
    );
    assert_eq!(
        state(&own_commenced),
        Abandoned,
        "the OR-join finishes the group"
    );
    let other_commenced = group(
        OR_FIRST,
        &[
            (&[Abandoned, Planned], false),
            (&[Completed, Underway], true),
        ],
        Decision::Undecided,
    );
    assert_eq!(
        state(&other_commenced),
        Underway,
        "the commenced branches' state"
    );
    let none_commenced = group(
        OR_FIRST,
        &[
            (&[Abandoned, Planned], false),
            (&[Available, Planned], false),
        ],
        Decision::Undecided,
    );
    assert_eq!(
        state(&none_commenced),
        Abandoned,
        "the algorithm over all members"
    );
}

#[test]
fn c11_the_global_timeout_makes_no_group_decision() {
    let running = two(OR_FIRST, Available, Decision::Undecided);
    assert_eq!(decide(&running, Action::GlobalTimeout), Outcome::Nothing);
}

#[test]
fn c12_the_first_branch_to_finish_finishes_the_group() {
    let first = group(
        OR_FIRST,
        &[
            (&[Completed, Completed], true),
            (&[Underway, Planned], true),
        ],
        Decision::Undecided,
    );
    assert_eq!(state(&first), Completed);
    assert_eq!(
        completion(&first),
        Some(vec![1]),
        "Table A row 5 closes the other"
    );
}
