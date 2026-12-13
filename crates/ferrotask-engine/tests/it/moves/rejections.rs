// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A proposal rejected or withdrawn, and what each leaves of its target.

use super::*;

#[test]
fn a_rejected_proposal_leaves_its_target_unchanged() {
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::reject(
        &enable(),
        Decider::Performer,
        person(),
        Some(reason()),
        &planned_enable(),
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(ProposalState::Rejected, decided.proposal.state);
    assert_eq!(Some(Box::new(person())), decided.proposal.decided_by);
    assert!(decided.proposal.decided_time.is_some());
    assert_eq!(StructureEventKind::ProposalRejected, decided.event.kind);
    assert_eq!(EventSource::Performer, decided.event.source);
    assert_eq!(Some(Box::new(reason())), decided.event.reason);
    assert_eq!(None, decided.act);
    assert_eq!(None, decided.attribution);
}

#[test]
fn a_rejected_data_absent_proposal_cancels_an_optional_task() {
    let target = task(PERSON, TaskState::Planned, None);
    let absent = pending(ProposalKind::DataAbsent, None, &target);
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::reject(
        &absent,
        Decider::Performer,
        person(),
        None,
        &target,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(
        Some(Act::Task(Move {
            verb: TaskTransition::Cancel,
            to: TaskState::Cancelled,
            cause: Cause::Performer,
        })),
        decided.act
    );
}

#[test]
fn a_rejected_data_absent_proposal_abandons_a_required_task() {
    let target = Target::Task {
        item: Item::Task(PERSON),
        state: TaskState::Planned,
        engine: None,
        necessity: Necessity::Required,
    };
    let absent = pending(ProposalKind::DataAbsent, None, &target);
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::reject(
        &absent,
        Decider::Performer,
        person(),
        None,
        &target,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(
        Some(Act::Task(Move {
            verb: TaskTransition::Abandon,
            to: TaskState::Abandoned,
            cause: Cause::Performer,
        })),
        decided.act
    );
}

// Withdrawing.

#[test]
fn a_proposal_whose_basis_no_longer_gives_the_move_is_withdrawn() {
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::withdraw(&enable(), Withdrawal::BasisGone, stamp(5, &now)).unwrap();
    assert_eq!(ProposalState::Withdrawn, decided.proposal.state);
    assert_eq!(None, decided.proposal.decided_by);
    assert!(decided.proposal.decided_time.is_some());
    assert_eq!(StructureEventKind::ProposalWithdrawn, decided.event.kind);
    assert_eq!(EventSource::System, decided.event.source);
    assert_eq!(None, decided.event.actor);
    assert_eq!(
        Some(Withdrawal::BasisGone.comment().to_owned()),
        decided.event.comment
    );
}

#[test]
fn a_proposal_whose_target_ended_is_withdrawn() {
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::withdraw(&enable(), Withdrawal::TargetEnded, stamp(5, &now)).unwrap();
    assert_eq!(ProposalState::Withdrawn, decided.proposal.state);
    assert_eq!(
        Some(Withdrawal::TargetEnded.comment().to_owned()),
        decided.event.comment
    );
}

#[test]
fn a_decided_proposal_is_not_withdrawn() {
    let now = at("2027-01-04T12:05:00Z");
    let withdrawn = proposal::withdraw(&enable(), Withdrawal::BasisGone, stamp(5, &now))
        .unwrap()
        .proposal;
    let refused = proposal::withdraw(&withdrawn, Withdrawal::TargetEnded, stamp(6, &now));
    assert_eq!(
        Err(ProposalRefusal::NotPending(ProposalState::Withdrawn)),
        refused
    );
}

// The never-list, as a proposal or a hold meets it.
