// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Table B, the `ADHOC_GROUP` row: one test per column.

use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_engine::group::decide::{Action, Evaluation, Outcome, Refusal, decide, may_dispatch};
use ferrotask_engine::group::{Choice, Decision, Kind, Override};
use ferrotask_engine::lifecycle::TimeoutSource;
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle::Available;

use super::{abandoned, choice, decided, event, passes, race, resume, two};

const ADHOC: Kind = choice(Choice::Adhoc, Override::Prohibited);

#[test]
fn c01_a_branch_event_decides_nothing() {
    let undecided = two(ADHOC, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, event(0, Trigger::Workflow)),
        Outcome::Nothing
    );
}

#[test]
fn c02_commencing_a_task_of_a_branch_decides_and_releases_its_dispatch() {
    let undecided = two(ADHOC, Available, Decision::Undecided);
    assert!(
        !may_dispatch(&undecided, 0),
        "no automatic dispatch before the choice"
    );
    assert_eq!(
        decide(&undecided, Action::Commence { branch: 0 }),
        decided(Some(0))
    );
    let chosen = two(ADHOC, Available, Decision::Chosen(0));
    assert!(may_dispatch(&chosen, 0));
    assert!(!may_dispatch(&chosen, 1));
}

#[test]
fn c03_an_override_needs_no_override_type() {
    for policy in [Override::Prohibited, Override::AllowedWithReason] {
        let undecided = two(
            choice(Choice::Adhoc, policy),
            Available,
            Decision::Undecided,
        );
        assert_eq!(
            decide(
                &undecided,
                Action::Override {
                    branch: 1,
                    reason: false
                }
            ),
            Outcome::Accepted
        );
    }
}

#[test]
fn c04_cancelling_a_first_task_decides_nothing() {
    let undecided = two(ADHOC, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::CancelFirstTask { branch: 1 }),
        Outcome::Nothing
    );
}

#[test]
fn c05_an_adhoc_group_has_no_evaluation() {
    let undecided = two(ADHOC, Available, Decision::Undecided);
    assert_eq!(
        decide(
            &undecided,
            Action::Evaluate {
                result: Evaluation::NoMatch,
                trigger: Trigger::Workflow
            }
        ),
        Outcome::Refused(Refusal::NotApplicable)
    );
}

#[test]
fn c06_a_choice_under_override_type_has_no_effect() {
    let undecided = two(
        choice(Choice::Adhoc, Override::Allowed),
        Available,
        Decision::Undecided,
    );
    assert_eq!(
        decide(
            &undecided,
            Action::Choose {
                branch: 0,
                reason: false
            }
        ),
        Outcome::Nothing
    );
}

#[test]
fn c07_a_resume_onto_a_branch_ignores_override_type() {
    let undecided = two(
        choice(Choice::Adhoc, Override::Allowed),
        Available,
        Decision::Undecided,
    );
    assert_eq!(
        decide(&undecided, resume(0, Firing::NonHuman, Trigger::Workflow)),
        decided(Some(0))
    );
    assert_eq!(
        decide(&undecided, resume(0, Firing::Human, Trigger::PatientData)),
        Outcome::Proposed(Some(0))
    );
    let chosen = two(ADHOC, Available, Decision::Chosen(1));
    assert_eq!(
        decide(&chosen, resume(0, Firing::Human, Trigger::Workflow)),
        Outcome::Reentered(0)
    );
}

#[test]
fn c08_a_resume_that_passes_the_group_never_decides_it() {
    passes(ADHOC, Decision::Undecided);
}

#[test]
fn c09_the_choice_groups_own_timeout_abandons_and_decides_nothing() {
    let undecided = two(ADHOC, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::GroupTimeout),
        abandoned(Available, TimeoutSource::ChoiceGroup)
    );
}

#[test]
fn c10_a_branch_timeout_decides_nothing() {
    let undecided = two(ADHOC, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::BranchTimeout { branch: 1 }),
        Outcome::Nothing
    );
}

#[test]
fn c11_the_global_timeout_breaks_the_implicit_wait() {
    let undecided = two(ADHOC, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::GlobalTimeout),
        abandoned(Available, TimeoutSource::Global)
    );
    let chosen = two(ADHOC, Available, Decision::Chosen(1));
    assert_eq!(decide(&chosen, Action::GlobalTimeout), Outcome::Nothing);
}

#[test]
fn c12_two_branches_race_and_one_commits() {
    race(ADHOC, Available, Decision::Undecided);
}
