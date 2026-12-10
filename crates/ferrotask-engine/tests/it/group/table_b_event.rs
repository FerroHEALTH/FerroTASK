// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Table B, the `EVENT_GROUP` row: one test per column.

use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_engine::group::decide::{Action, Outcome, Refusal, decide};
use ferrotask_engine::group::{Choice, Decision, Override};
use ferrotask_engine::lifecycle::TimeoutSource;
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle::Planned;

use super::{abandoned, choice, decided, event, passes, proposal, race, resume, two};

const EVENT: ferrotask_engine::group::Kind = choice(Choice::Event, Override::Prohibited);
const ALLOWED: ferrotask_engine::group::Kind = choice(Choice::Event, Override::Allowed);

#[test]
fn c01_the_first_branch_event_decides_or_proposes() {
    let undecided = two(EVENT, Planned, Decision::Undecided);
    assert_eq!(
        decide(&undecided, event(0, Trigger::Workflow)),
        decided(Some(0))
    );
    assert_eq!(
        decide(&undecided, event(1, Trigger::PatientData)),
        Outcome::Proposed(Some(1))
    );
    let waiting = two(ALLOWED, Planned, Decision::Undecided);
    assert_eq!(
        decide(&waiting, event(0, Trigger::Workflow)),
        Outcome::Proposed(Some(0))
    );
    let posted = two(EVENT, Planned, proposal(Some(1)));
    assert_eq!(
        decide(&posted, event(0, Trigger::Workflow)),
        Outcome::Proposed(Some(0)),
        "a further branch event posts its branch beside the first"
    );
}

#[test]
fn c02_commencing_a_task_of_a_branch_decides() {
    let undecided = two(EVENT, Planned, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::Commence { branch: 1 }),
        decided(Some(1))
    );
}

#[test]
fn c03_an_override_needs_override_type_to_allow_it() {
    let undecided = |policy| two(choice(Choice::Event, policy), Planned, Decision::Undecided);
    let over = |reason| Action::Override { branch: 0, reason };
    assert_eq!(
        decide(&undecided(Override::Prohibited), over(true)),
        Outcome::Refused(Refusal::OverrideProhibited)
    );
    assert_eq!(
        decide(&undecided(Override::Allowed), over(false)),
        Outcome::Accepted
    );
    assert_eq!(
        decide(&undecided(Override::AllowedWithReason), over(false)),
        Outcome::Refused(Refusal::ReasonMissing)
    );
    assert_eq!(
        decide(&undecided(Override::AllowedWithReason), over(true)),
        Outcome::Accepted
    );
}

#[test]
fn c04_cancelling_a_first_task_decides_nothing() {
    let undecided = two(EVENT, Planned, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::CancelFirstTask { branch: 0 }),
        Outcome::Nothing
    );
}

#[test]
fn c05_an_event_group_has_no_evaluation() {
    let undecided = two(EVENT, Planned, Decision::Undecided);
    assert_eq!(
        decide(
            &undecided,
            Action::Evaluate {
                result: ferrotask_engine::group::decide::Evaluation::Match(0),
                trigger: Trigger::Workflow,
            }
        ),
        Outcome::Refused(Refusal::NotApplicable)
    );
}

#[test]
fn c06_a_performer_chooses_where_override_type_allows() {
    let posted = |policy| two(choice(Choice::Event, policy), Planned, proposal(Some(0)));
    assert_eq!(
        decide(&posted(Override::Allowed), Action::Confirm),
        decided(Some(0))
    );
    assert_eq!(
        decide(
            &posted(Override::Allowed),
            Action::Choose {
                branch: 1,
                reason: false
            }
        ),
        decided(Some(1))
    );
    assert_eq!(
        decide(
            &posted(Override::AllowedWithReason),
            Action::Choose {
                branch: 1,
                reason: false
            }
        ),
        Outcome::Refused(Refusal::ReasonMissing)
    );
    assert_eq!(
        decide(
            &posted(Override::Prohibited),
            Action::Choose {
                branch: 1,
                reason: true
            }
        ),
        Outcome::Refused(Refusal::OverrideProhibited)
    );
}

#[test]
fn c07_a_resume_onto_a_branch_decides_proposes_or_reenters() {
    let undecided = two(EVENT, Planned, Decision::Undecided);
    assert_eq!(
        decide(&undecided, resume(1, Firing::Human, Trigger::Workflow)),
        decided(Some(1))
    );
    assert_eq!(
        decide(&undecided, resume(1, Firing::NonHuman, Trigger::Workflow)),
        decided(Some(1)),
        "other workflow input such as a timer decides"
    );
    assert_eq!(
        decide(&undecided, resume(1, Firing::Human, Trigger::PatientData)),
        Outcome::Proposed(Some(1))
    );
    let waiting = two(ALLOWED, Planned, Decision::Undecided);
    assert_eq!(
        decide(&waiting, resume(0, Firing::NonHuman, Trigger::Workflow)),
        Outcome::Proposed(Some(0))
    );
    let chosen = two(EVENT, Planned, Decision::Chosen(0));
    assert_eq!(
        decide(&chosen, resume(1, Firing::Human, Trigger::Workflow)),
        Outcome::Reentered(1)
    );
}

#[test]
fn c08_a_resume_that_passes_the_group_never_decides_it() {
    passes(EVENT, Decision::Undecided);
}

#[test]
fn c09_the_choice_groups_own_timeout_abandons_and_decides_nothing() {
    let undecided = two(EVENT, Planned, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::GroupTimeout),
        abandoned(Planned, TimeoutSource::ChoiceGroup)
    );
    let chosen = two(EVENT, Planned, Decision::Chosen(0));
    assert_eq!(decide(&chosen, Action::GroupTimeout), Outcome::Nothing);
}

#[test]
fn c10_a_branch_timeout_decides_nothing() {
    let undecided = two(EVENT, Planned, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::BranchTimeout { branch: 0 }),
        Outcome::Nothing
    );
}

#[test]
fn c11_the_global_timeout_abandons_an_undecided_group() {
    let undecided = two(EVENT, Planned, Decision::Undecided);
    assert_eq!(
        decide(&undecided, Action::GlobalTimeout),
        abandoned(Planned, TimeoutSource::Global)
    );
    let chosen = two(EVENT, Planned, Decision::Chosen(1));
    assert_eq!(decide(&chosen, Action::GlobalTimeout), Outcome::Nothing);
}

#[test]
fn c12_two_branches_race_and_one_commits() {
    race(EVENT, Planned, Decision::Undecided);
}
