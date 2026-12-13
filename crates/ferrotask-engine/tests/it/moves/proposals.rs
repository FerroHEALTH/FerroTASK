// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! How a proposal is made: its event, its trigger, one at a time, after a rejection, and its kind.

use super::*;

#[test]
fn a_proposal_is_made_pending_with_its_event() {
    let now = at("2027-01-04T12:00:00Z");
    let made = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::Enable)),
        &planned_enable(),
        Prior::None,
        stamp(4, &now),
    )
    .unwrap();
    assert_eq!(ProposalState::Pending, made.proposal.state);
    assert_eq!("2027-01-04T12:00:00Z", made.proposal.created_time.value);
    assert_eq!(None, made.proposal.decided_time);
    assert_eq!(None, made.proposal.decided_by);
    assert_eq!(
        Some(vec!["systolic_pressure".to_owned()]),
        made.proposal.basis
    );
    assert_eq!("pending", json(&made.event)["change"]["state"]);
    assert_eq!(EventSource::System.as_str(), json(&made.event)["source"]);
    assert_eq!(None, json(&made.event).get("actor"));
    assert_eq!("RECORD_EVENT", json(&made.event)["_type"]);
    assert_eq!(uid_json(&made.proposal.uid), json(&made.event)["target"]);
    assert_eq!(
        uid_json(&made.proposal.target),
        json(&made.event)["change"]["target"]
    );
}

#[test]
fn a_trigger_proposal_is_recorded_from_its_state_trigger() {
    let now = at("2027-01-04T12:00:00Z");
    let made = proposal::propose(
        candidate(ProposalKind::Trigger, Some(TaskTransition::Cancel)),
        &task(
            PERSON,
            TaskState::Available,
            Some(EngineMove::Exit(ExitOutcome::Cancelled)),
        ),
        Prior::None,
        stamp(1, &now),
    )
    .unwrap();
    assert_eq!(
        EventSource::StateTrigger.as_str(),
        json(&made.event)["source"]
    );
}

#[test]
fn no_second_proposal_is_made_while_one_is_pending() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::Enable)),
        &planned_enable(),
        Prior::Pending,
        stamp(1, &now),
    );
    assert_eq!(Err(ProposalRefusal::AlreadyPending), refused);
}

#[test]
fn a_rejected_move_is_not_proposed_again_until_its_basis_changes() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::Enable)),
        &planned_enable(),
        Prior::RejectedBasisUnchanged,
        stamp(1, &now),
    );
    assert_eq!(Err(ProposalRefusal::RejectedUnchanged), refused);
}

#[test]
fn a_rejected_move_is_proposed_again_once_its_basis_changed() {
    let now = at("2027-01-04T12:00:00Z");
    let made = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::Enable)),
        &planned_enable(),
        Prior::RejectedBasisChanged,
        stamp(1, &now),
    );
    assert!(made.is_ok(), "{made:?}");
}

#[test]
fn a_choice_proposal_names_a_branch() {
    let mut choice = candidate(ProposalKind::Choice, None);
    choice.branch_id = None;
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(choice, &Target::Scope, Prior::None, stamp(1, &now));
    assert_eq!(Err(ProposalRefusal::BranchMismatch), refused);
}

#[test]
fn only_a_choice_proposal_names_a_branch() {
    let mut exit = candidate(ProposalKind::Exit, None);
    exit.branch_id = Some("b1".to_owned());
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(exit, &Target::Scope, Prior::None, stamp(1, &now));
    assert_eq!(Err(ProposalRefusal::BranchMismatch), refused);
}

#[test]
fn an_enable_proposal_applies_enable_only() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::StartEarly)),
        &planned_enable(),
        Prior::None,
        stamp(1, &now),
    );
    assert_eq!(Err(ProposalRefusal::TransitionMismatch), refused);
}

#[test]
fn a_proposal_kind_outside_its_set_is_refused() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = proposal::propose(
        candidate(ProposalKind::Other("guess".to_owned()), None),
        &Target::Scope,
        Prior::None,
        stamp(1, &now),
    );
    assert_eq!(Err(ProposalRefusal::NotAKind("guess".to_owned())), refused);
}

// Confirming.
