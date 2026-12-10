// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The state of a group with no chosen or commenced branch (section 7.4,
//! #359): the §7.3.1 algorithm over all its members, never `Initial`; the
//! timeouts on a held group's first tasks; and the automation policy on a
//! group decision patient data steers.

use ferrotask_engine::automation::load::{Handling, Move, move_handling};
use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_engine::group::decide::{Action, Evaluation, Outcome, TaskMove, decide};
use ferrotask_engine::group::state::state;
use ferrotask_engine::group::{Choice, Decision, Kind, Mode, Override, Pending};
use ferrotask_engine::lifecycle::{Cause, STATES, TimeoutSource, Verb};
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle::{
    self, Abandoned, Available, Cancelled, Completed, Planned, Underway,
};

use super::{choice, group, proposal, two};

/// Every kind of group, choice groups under `prohibited`.
const KINDS: [Kind; 9] = [
    Kind::Sequential,
    Kind::Parallel(Mode::AndAllPaths),
    Kind::Parallel(Mode::XorOnePath),
    Kind::Parallel(Mode::OrFirstCompleted),
    Kind::Parallel(Mode::OrAllStarted),
    choice(Choice::Event, Override::Prohibited),
    choice(Choice::Adhoc, Override::Prohibited),
    choice(Choice::Condition, Override::Prohibited),
    choice(Choice::Decision, Override::Prohibited),
];

/// One branch for a sequential group, two for every other kind.
fn shaped(
    kind: Kind,
    members: &[TaskLifecycle],
    decision: Decision,
) -> ferrotask_engine::group::Group {
    if kind == Kind::Sequential {
        group(kind, &[(members, false)], decision)
    } else {
        group(kind, &[(members, false), (members, false)], decision)
    }
}

#[test]
fn an_undecided_or_uncommenced_group_shows_its_open_members() {
    let adhoc = two(
        choice(Choice::Adhoc, Override::Prohibited),
        Available,
        Decision::Undecided,
    );
    assert_eq!(state(&adhoc), Available);
    let or_first = two(
        Kind::Parallel(Mode::OrFirstCompleted),
        Available,
        Decision::Undecided,
    );
    assert_eq!(state(&or_first), Available);
    let condition = two(
        choice(Choice::Condition, Override::Prohibited),
        Planned,
        proposal(Some(0)),
    );
    assert_eq!(state(&condition), Planned);
    let held = two(
        choice(Choice::Decision, Override::Allowed),
        Planned,
        Decision::Pending(Pending::Unknown),
    );
    assert_eq!(state(&held), Planned);
}

#[test]
fn a_group_whose_tasks_all_end_cancelled_with_no_branch_shows_cancelled() {
    for kind in KINDS {
        let decision = if kind.is_xor() {
            Decision::NoBranch
        } else {
            Decision::Undecided
        };
        let ended = shaped(kind, &[Cancelled, Cancelled], decision);
        assert_eq!(state(&ended), Cancelled, "{kind:?}");
    }
}

#[test]
fn no_group_state_is_initial_for_any_member_state() {
    for kind in KINDS {
        for first in STATES {
            for decision in [Decision::Undecided, Decision::Passed] {
                let s = state(&shaped(kind, &[first, Planned], decision));
                assert!(STATES.contains(&s), "{kind:?} {first:?}: {s:?}");
            }
        }
    }
}

#[test]
fn every_kind_passed_by_a_resume_ends_cancelled_once_its_tasks_are_terminal() {
    for kind in KINDS {
        let passed = shaped(kind, &[Cancelled, Cancelled], Decision::Passed);
        assert_eq!(state(&passed), Cancelled, "{kind:?}");
        let open = shaped(kind, &[Cancelled, Planned], Decision::Passed);
        assert_eq!(state(&open), Planned, "{kind:?} while a member is open");
    }
}

#[test]
fn a_passed_or_first_completed_group_whose_held_task_finishes_ends_completed() {
    let held = group(
        Kind::Parallel(Mode::OrFirstCompleted),
        &[
            (&[Underway, Cancelled], true),
            (&[Cancelled, Cancelled], false),
        ],
        Decision::Passed,
    );
    assert_eq!(state(&held), Underway);
    let finished = group(
        Kind::Parallel(Mode::OrFirstCompleted),
        &[
            (&[Completed, Cancelled], true),
            (&[Cancelled, Cancelled], false),
        ],
        Decision::Passed,
    );
    assert_eq!(state(&finished), Completed);
}

#[test]
fn a_chosen_branch_alone_gives_the_state_of_a_decided_group() {
    let decided = group(
        Kind::Parallel(Mode::XorOnePath),
        &[
            (&[Completed, Completed], true),
            (&[Cancelled, Cancelled], false),
        ],
        Decision::Chosen(0),
    );
    assert_eq!(state(&decided), Completed);
    let abandoned = group(
        choice(Choice::Event, Override::Prohibited),
        &[(&[Abandoned, Planned], false), (&[Planned, Planned], false)],
        Decision::Undecided,
    );
    assert_eq!(
        state(&abandoned),
        Abandoned,
        "a group timeout abandons the task plan"
    );
}

#[test]
fn a_held_groups_timeouts_abandon_its_first_tasks_by_state() {
    // An `override` made the first task of branch 0 available.
    for kind in [
        Choice::Event,
        Choice::Adhoc,
        Choice::Condition,
        Choice::Decision,
    ] {
        for decision in [Decision::Undecided, Decision::Pending(Pending::Unknown)] {
            if decision == Decision::Undecided
                && matches!(kind, Choice::Condition | Choice::Decision)
            {
                continue;
            }
            let held = group(
                choice(kind, Override::Prohibited),
                &[(&[Available, Planned], false), (&[Planned, Planned], false)],
                decision,
            );
            for (action, source) in [
                (Action::GroupTimeout, TimeoutSource::ChoiceGroup),
                (Action::GlobalTimeout, TimeoutSource::Global),
            ] {
                assert_eq!(
                    decide(&held, action),
                    Outcome::Abandoned(vec![
                        TaskMove {
                            branch: 0,
                            member: 0,
                            verb: Verb::CantComplete,
                            cause: Cause::Timeout(source),
                        },
                        TaskMove {
                            branch: 1,
                            member: 0,
                            verb: Verb::CantDo,
                            cause: Cause::Timeout(source),
                        },
                    ]),
                    "{kind:?} {source:?}"
                );
            }
        }
    }
}

#[test]
fn a_patient_data_branch_selection_is_a_proposal_without_a_grant_or_the_switch() {
    let handling = move_handling(Move::Decide {
        firing: Firing::NonHuman,
        trigger: Trigger::PatientData,
    });
    assert_eq!(
        handling,
        Handling::Proposal,
        "never grantable, so no grant or switch is read"
    );
    for kind in [Choice::Condition, Choice::Decision] {
        let arrived = two(
            choice(kind, Override::Prohibited),
            Planned,
            Decision::Undecided,
        );
        for result in [Evaluation::Match(1), Evaluation::NoMatch] {
            let proposed = decide(
                &arrived,
                Action::Evaluate {
                    result,
                    trigger: Trigger::PatientData,
                },
            );
            assert!(
                matches!(proposed, Outcome::Proposed(_)),
                "{kind:?} {result:?}"
            );
        }
    }
}
