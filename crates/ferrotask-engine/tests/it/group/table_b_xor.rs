// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Table B, the `xor_one_path` row: one test per column.

use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_engine::group::decide::{Action, Evaluation, Outcome, Refusal, decide};
use ferrotask_engine::group::{Decision, Kind, Mode};
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle::Available;

use super::{decided, event, passes, race, resume, two};

const XOR: Kind = Kind::Parallel(Mode::XorOnePath);

#[test]
fn c01_a_branch_event_decides_nothing() {
    let undecided = two(XOR, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, event(1, Trigger::Workflow)),
        Outcome::Nothing
    );
}

#[test]
fn c02_commencing_a_task_of_a_branch_decides() {
    let undecided = two(XOR, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::Commence { branch: 1 }),
        decided(Some(1))
    );
}

#[test]
fn c03_an_override_is_the_performers_choice() {
    let undecided = two(XOR, Available, Decision::Undecided);
    assert_eq!(
        decide(
            &undecided,
            Action::Override {
                branch: 0,
                reason: false
            }
        ),
        Outcome::Accepted
    );
}

#[test]
fn c04_cancelling_a_first_task_decides_nothing() {
    let undecided = two(XOR, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::CancelFirstTask { branch: 0 }),
        Outcome::Nothing
    );
}

#[test]
fn c05_an_xor_group_has_no_evaluation() {
    let undecided = two(XOR, Available, Decision::Undecided);
    assert_eq!(
        decide(
            &undecided,
            Action::Evaluate {
                result: Evaluation::Unknown,
                trigger: Trigger::Workflow
            }
        ),
        Outcome::Refused(Refusal::NotApplicable)
    );
}

#[test]
fn c06_override_type_belongs_to_choice_groups_only() {
    let undecided = two(XOR, Available, Decision::Undecided);
    assert_eq!(
        decide(
            &undecided,
            Action::Choose {
                branch: 0,
                reason: true
            }
        ),
        Outcome::Refused(Refusal::NotApplicable)
    );
}

#[test]
fn c07_a_resume_onto_a_branch_decides_as_in_an_adhoc_group() {
    let undecided = two(XOR, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, resume(1, Firing::NonHuman, Trigger::Workflow)),
        decided(Some(1))
    );
    assert_eq!(
        decide(
            &undecided,
            resume(1, Firing::NonHuman, Trigger::PatientData)
        ),
        Outcome::Proposed(Some(1))
    );
    let chosen = two(XOR, Available, Decision::Chosen(0));
    assert_eq!(
        decide(&chosen, resume(1, Firing::Human, Trigger::Workflow)),
        Outcome::Reentered(1)
    );
}

#[test]
fn c08_a_resume_that_passes_the_group_never_decides_it() {
    passes(XOR, Decision::Undecided);
}

#[test]
fn c09_an_xor_group_has_no_timeout_of_its_own() {
    let undecided = two(XOR, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::GroupTimeout),
        Outcome::Refused(Refusal::NotApplicable)
    );
}

#[test]
fn c10_a_branch_timeout_decides_nothing() {
    let undecided = two(XOR, Available, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::BranchTimeout { branch: 1 }),
        Outcome::Nothing
    );
}

#[test]
fn c11_the_global_timeout_leaves_the_available_first_tasks() {
    let undecided = two(XOR, Available, Decision::Undecided);
    assert_eq!(decide(&undecided, Action::GlobalTimeout), Outcome::Nothing);
}

#[test]
fn c12_two_branches_race_and_one_commits() {
    race(XOR, Available, Decision::Undecided);
}
