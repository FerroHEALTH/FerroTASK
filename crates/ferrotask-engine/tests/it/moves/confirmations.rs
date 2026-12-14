// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A proposal confirmed: by whom, once, while it fits its target, and what each kind applies.

use super::*;

#[test]
fn a_confirmed_proposal_is_the_confirming_persons_act() {
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &enable(),
        Decider::Performer,
        person(),
        &planned_enable(),
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(ProposalState::Confirmed, decided.proposal.state);
    assert_eq!(Some(Box::new(person())), decided.proposal.decided_by);
    assert_eq!(
        Some("2027-01-04T12:05:00Z"),
        decided
            .proposal
            .decided_time
            .as_deref()
            .map(|t| t.value.as_str())
    );
    assert_eq!("confirmed", json(&decided.event)["change"]["state"]);
    assert_eq!(
        EventSource::Performer.as_str(),
        json(&decided.event)["source"]
    );
    assert_eq!(
        serde_json::to_value(person()).unwrap(),
        json(&decided.event)["actor"]
    );
    assert_eq!(
        Some(Act::Task(Move {
            verb: TaskTransition::Enable,
            to: TaskState::Available,
            cause: Cause::Confirmed(EngineMove::Availability),
        })),
        decided.act
    );
    let attribution = decided.attribution.unwrap();
    assert_eq!(EventSource::Performer, Attribution::SOURCE);
    assert_eq!(person(), attribution.actor);
    assert_eq!(decided.proposal.uid, attribution.proposal);
}

#[test]
fn the_deployments_confirming_role_confirms_a_proposal() {
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &enable(),
        Decider::ConfirmingRole,
        person(),
        &planned_enable(),
        stamp(5, &now),
    );
    assert!(decided.is_ok(), "{decided:?}");
}

#[test]
fn a_caller_who_may_not_decide_is_refused_a_confirmation() {
    let now = at("2027-01-04T12:05:00Z");
    let refused = proposal::confirm(
        &enable(),
        Decider::Unentitled,
        person(),
        &planned_enable(),
        stamp(5, &now),
    );
    assert_eq!(Err(ProposalRefusal::NotEntitled), refused);
}

#[test]
fn a_caller_who_may_not_decide_is_refused_a_rejection() {
    let now = at("2027-01-04T12:05:00Z");
    let refused = proposal::reject(
        &enable(),
        Decider::Unentitled,
        person(),
        None,
        &planned_enable(),
        stamp(5, &now),
    );
    assert_eq!(Err(ProposalRefusal::NotEntitled), refused);
}

#[test]
fn a_decided_proposal_is_not_confirmed_again() {
    let now = at("2027-01-04T12:05:00Z");
    let confirmed = proposal::confirm(
        &enable(),
        Decider::Performer,
        person(),
        &planned_enable(),
        stamp(5, &now),
    )
    .unwrap()
    .proposal;
    let refused = proposal::confirm(
        &confirmed,
        Decider::Performer,
        person(),
        &planned_enable(),
        stamp(6, &now),
    );
    assert_eq!(
        Err(ProposalRefusal::NotPending(ProposalState::Confirmed)),
        refused
    );
}

#[test]
fn a_confirmation_is_refused_when_the_move_no_longer_fits_the_target() {
    let now = at("2027-01-04T12:05:00Z");
    let refused = proposal::confirm(
        &enable(),
        Decider::Performer,
        person(),
        &task(PERSON, TaskState::Available, Some(EngineMove::Availability)),
        stamp(5, &now),
    );
    assert!(
        matches!(
            refused,
            Err(ProposalRefusal::Lifecycle(Refusal::NoTransition { .. }))
        ),
        "{refused:?}"
    );
}

#[test]
fn a_confirmed_choice_chooses_its_branch() {
    let choice = pending(ProposalKind::Choice, None, &Target::Scope);
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &choice,
        Decider::Performer,
        person(),
        &Target::Scope,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(Some(Act::Choose("b2".to_owned())), decided.act);
}

#[test]
fn a_confirmed_exit_of_a_group_is_applied_by_the_executor() {
    let exit = pending(ProposalKind::Exit, None, &Target::Scope);
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &exit,
        Decider::Performer,
        person(),
        &Target::Scope,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(Some(Act::Scope), decided.act);
}

#[test]
fn a_confirmed_data_absent_proposal_starts_the_task_early() {
    let target = task(PERSON, TaskState::Planned, None);
    let absent = pending(ProposalKind::DataAbsent, None, &target);
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &absent,
        Decider::Performer,
        person(),
        &target,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(
        Some(Act::Task(Move {
            verb: TaskTransition::StartEarly,
            to: TaskState::Available,
            cause: Cause::Performer,
        })),
        decided.act
    );
}

// Rejecting.

#[test]
fn a_confirmed_priority_proposal_sets_its_priority_on_the_task() {
    let now = at("2027-01-04T12:05:00Z");
    let target = task(PERSON, TaskState::Available, None);
    let proposed = pending(ProposalKind::Priority, None, &target);
    assert_eq!(Some(Box::new(stat())), proposed.priority);
    let decided = proposal::confirm(
        &proposed,
        Decider::Performer,
        person(),
        &target,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(Some(Act::Priority(stat())), decided.act);
}

#[test]
fn a_priority_proposal_names_its_priority_and_no_other_kind_does() {
    let now = at("2027-01-04T12:00:00Z");
    let target = task(PERSON, TaskState::Available, None);
    let mut bare = candidate(ProposalKind::Priority, None);
    bare.priority = None;
    assert!(matches!(
        proposal::propose(bare, &target, Prior::None, stamp(4, &now)),
        Err(ProposalRefusal::PriorityMismatch)
    ));
    let mut enable = candidate(ProposalKind::Enable, Some(TaskTransition::Enable));
    enable.priority = Some(stat());
    assert!(matches!(
        proposal::propose(enable, &planned_enable(), Prior::None, stamp(4, &now)),
        Err(ProposalRefusal::PriorityMismatch)
    ));
}

#[test]
fn a_confirmed_dispatch_proposal_is_the_dispatch_as_the_persons_act() {
    let now = at("2027-01-04T12:05:00Z");
    let target = task(
        SYSTEM_EHR,
        TaskState::Available,
        Some(EngineMove::BlockingDispatch),
    );
    let mut made = candidate(ProposalKind::Dispatch, Some(TaskTransition::Commence));
    made.arguments = Some(vec![ParameterValue {
        name: "potassium".to_owned(),
        r#type: "Real".to_owned(),
        value: json!(5.9),
    }]);
    let proposed = proposal::propose(made, &target, Prior::None, stamp(4, &now))
        .unwrap()
        .proposal;
    assert_eq!(
        Some("potassium"),
        proposed
            .arguments
            .as_deref()
            .and_then(|inputs| inputs.first())
            .map(|input| input.name.as_str())
    );
    let decided = proposal::confirm(
        &proposed,
        Decider::Performer,
        person(),
        &target,
        stamp(5, &now),
    )
    .unwrap();
    assert_eq!(
        Some(Act::Dispatch(Move {
            verb: TaskTransition::Commence,
            to: TaskState::Underway,
            cause: Cause::Confirmed(EngineMove::BlockingDispatch),
        })),
        decided.act
    );
}

#[test]
fn a_dispatch_proposal_carries_its_arguments_and_no_other_kind_does() {
    let now = at("2027-01-04T12:00:00Z");
    let target = task(
        SYSTEM_EHR,
        TaskState::Available,
        Some(EngineMove::BlockingDispatch),
    );
    let mut bare = candidate(ProposalKind::Dispatch, Some(TaskTransition::Commence));
    bare.arguments = None;
    assert!(matches!(
        proposal::propose(bare, &target, Prior::None, stamp(4, &now)),
        Err(ProposalRefusal::ArgumentsMismatch)
    ));
    let mut enable = candidate(ProposalKind::Enable, Some(TaskTransition::Enable));
    enable.arguments = Some(Vec::new());
    assert!(matches!(
        proposal::propose(enable, &planned_enable(), Prior::None, stamp(4, &now)),
        Err(ProposalRefusal::ArgumentsMismatch)
    ));
}

#[test]
fn the_debug_rendering_of_a_confirmation_names_no_person_and_no_argument() {
    let now = at("2027-01-04T12:05:00Z");
    let target = task(
        SYSTEM_EHR,
        TaskState::Available,
        Some(EngineMove::BlockingDispatch),
    );
    let mut made = candidate(ProposalKind::Dispatch, Some(TaskTransition::Commence));
    made.arguments = Some(vec![ParameterValue {
        name: "potassium".to_owned(),
        r#type: "Real".to_owned(),
        value: json!(5.9),
    }]);
    let proposed = proposal::propose(made, &target, Prior::None, stamp(4, &now))
        .unwrap()
        .proposal;
    let named: PartyProxy =
        serde_json::from_value(json!({"_type": "PARTY_IDENTIFIED", "name": "nurse-a"})).unwrap();
    let decided = proposal::confirm(
        &proposed,
        Decider::Performer,
        named,
        &target,
        stamp(5, &now),
    )
    .unwrap();
    let rendered = format!("{decided:?}");
    assert!(
        !rendered.contains("nurse-a") && !rendered.contains("5.9"),
        "{rendered}"
    );
}
