// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The never-list rules a proposal or a hold meets.

use super::*;

/// The exit proposal of `transition` on a person's task in `state` whose
/// engine move is a cancelling exit.
fn person_exit(
    transition: TaskTransition,
    state: TaskState,
) -> Result<proposal::Made, ProposalRefusal> {
    let now = at("2027-01-04T12:00:00Z");
    proposal::propose(
        candidate(ProposalKind::Exit, Some(transition)),
        &task(
            PERSON,
            state,
            Some(EngineMove::Exit(ExitOutcome::Cancelled)),
        ),
        Prior::None,
        stamp(1, &now),
    )
}

#[test]
fn never_rule_1_the_engine_does_not_complete_an_ehr_task_and_a_confirmed_move_may() {
    let engine = EngineMove::DecisionEnded(
        openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus::Completed,
    );
    assert!(matches!(
        transition(
            Item::Task(SYSTEM_EHR),
            &TaskState::Underway,
            &TaskTransition::Finish,
            &Cause::Engine(engine.clone()),
        ),
        Err(Refusal::Never {
            rule: NeverRule::CompletesEhrTask,
            ..
        })
    ));
    let target = task(SYSTEM_EHR, TaskState::Underway, Some(engine));
    let decision = pending(
        ProposalKind::DecisionMove,
        Some(TaskTransition::Finish),
        &target,
    );
    let now = at("2027-01-04T12:05:00Z");
    let decided = proposal::confirm(
        &decision,
        Decider::Performer,
        person(),
        &target,
        stamp(5, &now),
    )
    .unwrap();
    assert!(matches!(
        decided.act,
        Some(Act::Task(Move {
            to: TaskState::Completed,
            ..
        }))
    ));
}

#[test]
fn never_rule_3_no_proposal_moves_a_record_to_entered_in_error() {
    let refused = person_exit(TaskTransition::MarkInError, TaskState::Available);
    assert!(
        matches!(
            refused,
            Err(ProposalRefusal::Lifecycle(Refusal::NotAdmitted { .. }))
        ),
        "{refused:?}"
    );
}

#[test]
fn never_rule_5_a_confirmed_exit_does_not_end_a_persons_started_task() {
    let refused = person_exit(TaskTransition::Cancel, TaskState::Underway);
    assert!(
        matches!(
            refused,
            Err(ProposalRefusal::Lifecycle(Refusal::NotAdmitted { .. }))
        ),
        "{refused:?}"
    );
}

#[test]
fn never_rule_5_a_persons_started_task_ends_through_a_hold() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = open_exit(None, &now);
    let ended = hold::acknowledge(
        &opened,
        Answerer::Owner,
        person(),
        None,
        PERSON,
        &TaskState::Underway,
        stamp(2, &now),
    )
    .unwrap();
    assert_eq!(
        Some(Move {
            verb: TaskTransition::Cancel,
            to: TaskState::Cancelled,
            cause: Cause::Engine(EngineMove::HoldEnded(TaskTransition::Cancel)),
        }),
        ended.applied
    );
}

#[test]
fn never_rule_7_proposal_and_hold_events_carry_no_clinical_value() {
    let now = at("2027-01-04T12:00:00Z");
    let made = proposal::propose(
        candidate(ProposalKind::Enable, Some(TaskTransition::Enable)),
        &planned_enable(),
        Prior::None,
        stamp(1, &now),
    )
    .unwrap();
    let withdrawn = proposal::withdraw(&made.proposal, Withdrawal::BasisGone, stamp(2, &now))
        .unwrap()
        .event;
    let opened = hold::open(
        subject(),
        PERSON,
        &TaskState::Underway,
        &Interruption::Join,
        stamp(3, &now),
    )
    .unwrap()
    .event;
    // NOTE: PROC 2.0.0 draft, "History model", rules 4 and 5: a proposal's creation carries its basis, the variables by name and never their values.
    assert_eq!(
        serde_json::json!(["systolic_pressure"]),
        json(&made.event)["change"]["basis"]
    );
    for event in [made.event, withdrawn, opened] {
        let event = json(&event);
        assert_eq!(None, event["change"].get("value"), "{event}");
        assert_eq!(None, event.get("instant"), "{event}");
    }
}

// Holds.
