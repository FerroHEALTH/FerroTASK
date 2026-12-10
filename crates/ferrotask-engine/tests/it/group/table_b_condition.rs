// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Table B, the `CONDITION_GROUP` row: one test per column. Each column's
//! checks take the choice kind, so the `DECISION_GROUP` row, "as
//! `CONDITION_GROUP`", runs the same checks.

use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_engine::group::decide::{Action, Decided, Evaluation, Outcome, Refusal, decide};
use ferrotask_engine::group::{Choice, Decision, Override, Pending};
use ferrotask_engine::lifecycle::TimeoutSource;
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle::Planned;

use super::{abandoned, cancelled, choice, decided, event, passes, proposal, race, resume, two};

const UNKNOWN: Decision = Decision::Pending(Pending::Unknown);

const fn evaluate(result: Evaluation, trigger: Trigger) -> Action {
    Action::Evaluate { result, trigger }
}

const fn choose(branch: usize, reason: bool) -> Action {
    Action::Choose { branch, reason }
}

const fn over(branch: usize, reason: bool) -> Action {
    Action::Override { branch, reason }
}

/// The decision with no branch chosen: every branch cancelled and left.
fn no_branch() -> Outcome {
    Outcome::Decided(Decided {
        branch: None,
        cancelled: cancelled(&[0, 1]),
        left: vec![0, 1],
    })
}

pub(super) fn c01(kind: Choice) {
    let pending = two(
        choice(kind, Override::Prohibited),
        Planned,
        proposal(Some(0)),
    );
    assert_eq!(
        decide(&pending, event(1, Trigger::Workflow)),
        Outcome::Nothing
    );
}

pub(super) fn c02(kind: Choice) {
    let k = choice(kind, Override::Prohibited);
    assert_eq!(
        decide(
            &two(k, Planned, Decision::Undecided),
            Action::Commence { branch: 0 }
        ),
        Outcome::Refused(Refusal::NotApplicable),
        "before the decision no task is available"
    );
    assert_eq!(
        decide(
            &two(k, Planned, proposal(Some(0))),
            Action::Commence { branch: 0 }
        ),
        decided(Some(0))
    );
    assert_eq!(
        decide(
            &two(k, Planned, Decision::Chosen(0)),
            Action::Commence { branch: 0 }
        ),
        Outcome::Accepted,
        "after the decision, ordinary control flow"
    );
}

pub(super) fn c03(kind: Choice) {
    let pending = |policy| two(choice(kind, policy), Planned, proposal(Some(0)));
    assert_eq!(
        decide(&pending(Override::Prohibited), over(0, false)),
        Outcome::Accepted,
        "on the evaluated branch, the confirmation"
    );
    assert_eq!(
        decide(&pending(Override::Prohibited), over(1, true)),
        Outcome::Refused(Refusal::OverrideProhibited)
    );
    assert_eq!(
        decide(&pending(Override::Allowed), over(1, false)),
        Outcome::Accepted
    );
    assert_eq!(
        decide(&pending(Override::AllowedWithReason), over(1, false)),
        Outcome::Refused(Refusal::ReasonMissing)
    );
    for policy in [
        Override::Prohibited,
        Override::Allowed,
        Override::AllowedWithReason,
    ] {
        let held = two(choice(kind, policy), Planned, UNKNOWN);
        assert_eq!(
            decide(&held, over(1, false)),
            Outcome::Accepted,
            "{policy:?}"
        );
        assert_eq!(
            decide(&held, Action::Commence { branch: 1 }),
            decided(Some(1)),
            "the commencement after it decides"
        );
    }
}

pub(super) fn c04(kind: Choice) {
    let pending = two(
        choice(kind, Override::Prohibited),
        Planned,
        proposal(Some(0)),
    );
    assert_eq!(
        decide(&pending, Action::CancelFirstTask { branch: 0 }),
        Outcome::Nothing
    );
}

pub(super) fn c05(kind: Choice) {
    let arrived = |policy| two(choice(kind, policy), Planned, Decision::Undecided);
    let prohibited = arrived(Override::Prohibited);
    assert_eq!(
        decide(
            &prohibited,
            evaluate(Evaluation::Match(1), Trigger::Workflow)
        ),
        decided(Some(1))
    );
    assert_eq!(
        decide(
            &prohibited,
            evaluate(Evaluation::Match(1), Trigger::PatientData)
        ),
        Outcome::Proposed(Some(1))
    );
    assert_eq!(
        decide(
            &prohibited,
            evaluate(Evaluation::NoMatch, Trigger::Workflow)
        ),
        no_branch()
    );
    assert_eq!(
        decide(
            &prohibited,
            evaluate(Evaluation::NoMatch, Trigger::PatientData)
        ),
        Outcome::Proposed(None)
    );
    assert_eq!(
        decide(
            &arrived(Override::Allowed),
            evaluate(Evaluation::NoMatch, Trigger::Workflow)
        ),
        Outcome::Proposed(None)
    );
    for policy in [
        Override::Prohibited,
        Override::Allowed,
        Override::AllowedWithReason,
    ] {
        for trigger in [Trigger::Workflow, Trigger::PatientData] {
            assert_eq!(
                decide(&arrived(policy), evaluate(Evaluation::Unknown, trigger)),
                Outcome::Held,
                "never defaulted: {policy:?} {trigger:?}"
            );
        }
    }
}

pub(super) fn c06(kind: Choice) {
    let posted = |policy, branch| two(choice(kind, policy), Planned, proposal(branch));
    assert_eq!(
        decide(&posted(Override::Prohibited, None), Action::Confirm),
        no_branch()
    );
    assert_eq!(
        decide(&posted(Override::Prohibited, None), choose(0, true)),
        Outcome::Refused(Refusal::OverrideProhibited)
    );
    assert_eq!(
        decide(&posted(Override::Prohibited, None), over(0, true)),
        Outcome::Refused(Refusal::OverrideProhibited)
    );
    assert_eq!(
        decide(&posted(Override::Allowed, None), choose(0, false)),
        decided(Some(0))
    );
    assert_eq!(
        decide(&posted(Override::Allowed, None), over(0, false)),
        Outcome::Accepted
    );
    assert_eq!(
        decide(&posted(Override::AllowedWithReason, None), choose(0, false)),
        Outcome::Refused(Refusal::ReasonMissing)
    );
    assert_eq!(
        decide(
            &posted(Override::AllowedWithReason, Some(0)),
            choose(1, true)
        ),
        decided(Some(1))
    );
    for policy in [
        Override::Prohibited,
        Override::Allowed,
        Override::AllowedWithReason,
    ] {
        let held = two(choice(kind, policy), Planned, UNKNOWN);
        assert_eq!(
            decide(&held, choose(1, false)),
            decided(Some(1)),
            "{policy:?}"
        );
        assert_eq!(
            decide(&held, Action::Confirm),
            Outcome::Refused(Refusal::NothingPending)
        );
    }
}

pub(super) fn c07(kind: Choice) {
    let k = choice(kind, Override::Prohibited);
    for pending in [proposal(Some(0)), UNKNOWN] {
        let group = two(k, Planned, pending);
        assert_eq!(
            decide(&group, resume(1, Firing::Human, Trigger::Workflow)),
            decided(Some(1))
        );
        assert_eq!(
            decide(&group, resume(1, Firing::Human, Trigger::PatientData)),
            Outcome::Proposed(Some(1))
        );
    }
    let waiting = two(choice(kind, Override::Allowed), Planned, proposal(Some(0)));
    assert_eq!(
        decide(&waiting, resume(1, Firing::NonHuman, Trigger::Workflow)),
        Outcome::Proposed(Some(1))
    );
    let chosen = two(k, Planned, Decision::Chosen(0));
    assert_eq!(
        decide(&chosen, resume(1, Firing::Human, Trigger::Workflow)),
        Outcome::Reentered(1)
    );
}

pub(super) fn c08(kind: Choice) {
    passes(choice(kind, Override::Prohibited), Decision::Undecided);
}

pub(super) fn c09(kind: Choice) {
    let k = choice(kind, Override::Prohibited);
    for pending in [proposal(Some(0)), proposal(None), UNKNOWN] {
        assert_eq!(
            decide(&two(k, Planned, pending), Action::GroupTimeout),
            abandoned(Planned, TimeoutSource::ChoiceGroup),
            "{pending:?}"
        );
    }
    assert_eq!(
        decide(&two(k, Planned, Decision::NoBranch), Action::GroupTimeout),
        Outcome::Nothing
    );
}

pub(super) fn c10(kind: Choice) {
    let k = choice(kind, Override::Prohibited);
    assert_eq!(
        decide(
            &two(k, Planned, proposal(Some(0))),
            Action::BranchTimeout { branch: 0 }
        ),
        Outcome::Refused(Refusal::NotApplicable),
        "no branch is reached before the decision"
    );
    assert_eq!(
        decide(
            &two(k, Planned, Decision::Chosen(0)),
            Action::BranchTimeout { branch: 0 }
        ),
        Outcome::Nothing
    );
}

pub(super) fn c11(kind: Choice) {
    let k = choice(kind, Override::Prohibited);
    for pending in [proposal(Some(1)), UNKNOWN] {
        assert_eq!(
            decide(&two(k, Planned, pending), Action::GlobalTimeout),
            abandoned(Planned, TimeoutSource::Global)
        );
    }
    assert_eq!(
        decide(&two(k, Planned, Decision::Chosen(1)), Action::GlobalTimeout),
        Outcome::Nothing
    );
}

pub(super) fn c12(kind: Choice) {
    race(
        choice(kind, Override::Prohibited),
        Planned,
        proposal(Some(0)),
    );
}

#[test]
fn c01_a_branch_event_decides_nothing() {
    c01(Choice::Condition);
}

#[test]
fn c02_no_task_is_available_before_the_decision() {
    c02(Choice::Condition);
}

#[test]
fn c03_an_override_then_commencement() {
    c03(Choice::Condition);
}

#[test]
fn c04_cancelling_a_first_task_decides_nothing() {
    c04(Choice::Condition);
}

#[test]
fn c05_the_evaluation_matches_matches_none_or_is_unknown() {
    c05(Choice::Condition);
}

#[test]
fn c06_a_performers_choice_under_override_type() {
    c06(Choice::Condition);
}

#[test]
fn c07_a_resume_onto_a_branch_of_a_pending_decision() {
    c07(Choice::Condition);
}

#[test]
fn c08_a_resume_that_passes_the_group_never_decides_it() {
    c08(Choice::Condition);
}

#[test]
fn c09_the_choice_groups_own_timeout_is_armed_while_pending() {
    c09(Choice::Condition);
}

#[test]
fn c10_no_branch_timeout_before_the_decision() {
    c10(Choice::Condition);
}

#[test]
fn c11_the_global_timeout_abandons_a_pending_decision() {
    c11(Choice::Condition);
}

#[test]
fn c12_two_branches_race_and_one_commits() {
    c12(Choice::Condition);
}
