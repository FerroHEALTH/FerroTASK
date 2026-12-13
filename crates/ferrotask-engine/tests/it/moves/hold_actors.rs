// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Who each hold's opening event names as its source.

use super::*;

fn opened_by(interruption: &Interruption) -> (EventSource, Option<Box<PartyProxy>>) {
    let now = at("2027-01-04T12:00:00Z");
    let event = hold::open(
        subject(),
        PERSON,
        &TaskState::Underway,
        interruption,
        stamp(1, &now),
    )
    .unwrap()
    .event;
    let event = json(&event);
    (
        serde_json::from_value(event["source"].clone()).unwrap(),
        event
            .get("actor")
            .map(|actor| Box::new(serde_json::from_value(actor.clone()).unwrap())),
    )
}

#[test]
fn an_exit_hold_is_the_engines_and_names_no_actor() {
    assert_eq!(
        (EventSource::System, None),
        opened_by(&Interruption::Exit {
            outcome: ExitOutcome::Cancelled,
            hold: None,
        })
    );
}

#[test]
fn a_join_hold_is_the_engines_and_names_no_actor() {
    assert_eq!((EventSource::System, None), opened_by(&Interruption::Join));
}

#[test]
fn a_timeout_hold_is_its_timers_and_names_no_actor() {
    assert_eq!(
        (EventSource::Timer, None),
        opened_by(&Interruption::Timeout(TimeoutOutcome::Abandon))
    );
}

#[test]
fn a_hold_a_person_s_execution_end_opens_names_that_person() {
    assert_eq!(
        (EventSource::Performer, Some(Box::new(person()))),
        opened_by(&ended_by(ExecutionEnd::Cancel, Source::Performer))
    );
}

#[test]
fn a_hold_a_service_s_execution_end_opens_names_that_service() {
    assert_eq!(
        (EventSource::Service, Some(Box::new(person()))),
        opened_by(&ended_by(ExecutionEnd::Replace, Source::Service))
    );
}
