// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Table B, the parallel row (`and_all_paths`, `or_all_started`): one test
//! per column, each over both modes.

use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_engine::group::decide::{Action, Evaluation, Outcome, Refusal, completion, decide};
use ferrotask_engine::group::state::state;
use ferrotask_engine::group::{Decision, Kind, Mode};
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle::{
    Available, Cancelled, Completed, Planned, Underway,
};

use super::{event, group, passes, resume, two};

const MODES: [Kind; 2] = [
    Kind::Parallel(Mode::AndAllPaths),
    Kind::Parallel(Mode::OrAllStarted),
];

#[test]
fn c01_there_is_no_decision() {
    for kind in MODES {
        let running = two(kind, Available, Decision::Undecided);
        assert_eq!(
            decide(&running, event(0, Trigger::PatientData)),
            Outcome::Nothing
        );
    }
}

#[test]
fn c02_commencing_decides_nothing_and_an_or_all_started_group_waits_for_it() {
    for kind in MODES {
        let running = two(kind, Available, Decision::Undecided);
        assert_eq!(
            decide(&running, Action::Commence { branch: 1 }),
            Outcome::Accepted
        );
    }
    let started = group(
        Kind::Parallel(Mode::OrAllStarted),
        &[
            (&[Completed, Completed], true),
            (&[Underway, Planned], true),
        ],
        Decision::Undecided,
    );
    assert_eq!(
        state(&started),
        Planned,
        "complete when all commenced have completed"
    );
    assert_eq!(completion(&started), None);
}

#[test]
fn c03_an_override_decides_nothing() {
    for kind in MODES {
        let running = two(kind, Planned, Decision::Undecided);
        assert_eq!(
            decide(
                &running,
                Action::Override {
                    branch: 0,
                    reason: false
                }
            ),
            Outcome::Accepted
        );
    }
}

#[test]
fn c04_cancelling_a_first_task_lets_control_flow_go_on() {
    for kind in MODES {
        let running = two(kind, Available, Decision::Undecided);
        assert_eq!(
            decide(&running, Action::CancelFirstTask { branch: 1 }),
            Outcome::Nothing
        );
    }
}

#[test]
fn c05_there_is_no_evaluation() {
    for kind in MODES {
        let running = two(kind, Available, Decision::Undecided);
        assert_eq!(
            decide(
                &running,
                Action::Evaluate {
                    result: Evaluation::NoMatch,
                    trigger: Trigger::Workflow
                }
            ),
            Outcome::Refused(Refusal::NotApplicable)
        );
    }
}

#[test]
fn c06_it_is_not_a_choice_group() {
    for kind in MODES {
        let running = two(kind, Available, Decision::Undecided);
        assert_eq!(
            decide(&running, Action::Confirm),
            Outcome::Refused(Refusal::NotApplicable)
        );
    }
}

#[test]
fn c07_a_resume_onto_a_branch_decides_nothing() {
    for kind in MODES {
        let running = two(kind, Available, Decision::Undecided);
        assert_eq!(
            decide(&running, resume(0, Firing::Human, Trigger::Workflow)),
            Outcome::Nothing
        );
        assert_eq!(
            decide(&running, resume(0, Firing::NonHuman, Trigger::PatientData)),
            Outcome::Proposed(Some(0))
        );
    }
}

#[test]
fn c08_a_resume_that_passes_the_group_and_its_state() {
    for kind in MODES {
        passes(kind, Decision::Undecided);
    }
    let and = group(
        Kind::Parallel(Mode::AndAllPaths),
        &[
            (&[Cancelled, Cancelled], false),
            (&[Completed, Cancelled], false),
        ],
        Decision::Passed,
    );
    assert_eq!(state(&and), Completed, "the algorithm over every branch");
    let or_all = group(
        Kind::Parallel(Mode::OrAllStarted),
        &[
            (&[Cancelled, Cancelled], false),
            (&[Cancelled, Cancelled], false),
        ],
        Decision::Passed,
    );
    assert_eq!(
        state(&or_all),
        Cancelled,
        "none commenced, cancelled once terminal"
    );
}

#[test]
fn c09_it_has_no_timeout_of_its_own() {
    for kind in MODES {
        let running = two(kind, Available, Decision::Undecided);
        assert_eq!(
            decide(&running, Action::GroupTimeout),
            Outcome::Refused(Refusal::NotApplicable)
        );
    }
}

#[test]
fn c10_a_branch_timeout_makes_no_group_decision() {
    for kind in MODES {
        let running = two(kind, Planned, Decision::Undecided);
        assert_eq!(
            decide(&running, Action::BranchTimeout { branch: 0 }),
            Outcome::Nothing
        );
    }
}

#[test]
fn c11_the_global_timeout_makes_no_group_decision() {
    for kind in MODES {
        let running = two(kind, Available, Decision::Undecided);
        assert_eq!(decide(&running, Action::GlobalTimeout), Outcome::Nothing);
    }
}

#[test]
fn c12_nothing_to_decide_and_or_all_started_completes_at_each_branch_completion() {
    let and = group(
        Kind::Parallel(Mode::AndAllPaths),
        &[
            (&[Completed, Completed], true),
            (&[Completed, Completed], true),
        ],
        Decision::Undecided,
    );
    assert_eq!(state(&and), Completed);
    assert_eq!(
        completion(&and),
        None,
        "Table A row 7 ends it with its branches"
    );
    let or_all = group(
        Kind::Parallel(Mode::OrAllStarted),
        &[
            (&[Completed, Completed], true),
            (&[Available, Planned], false),
        ],
        Decision::Undecided,
    );
    assert_eq!(state(&or_all), Completed);
    assert_eq!(
        completion(&or_all),
        Some(vec![1]),
        "Table A row 6 leaves the uncommenced"
    );
}
