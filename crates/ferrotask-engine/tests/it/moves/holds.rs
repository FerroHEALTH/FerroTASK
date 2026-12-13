// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Each way a hold opens, is acknowledged, expires or is released.

use super::*;

#[test]
fn each_interruption_gives_its_cause_and_outcome() {
    let cases = [
        (
            Interruption::Exit {
                outcome: ExitOutcome::Cancelled,
                hold: None,
            },
            HoldCause::Exit,
            TaskTransition::Cancel,
        ),
        (
            Interruption::Exit {
                outcome: ExitOutcome::Completed,
                hold: None,
            },
            HoldCause::Exit,
            TaskTransition::Cancel,
        ),
        (
            Interruption::Exit {
                outcome: ExitOutcome::Abandoned,
                hold: None,
            },
            HoldCause::Exit,
            TaskTransition::Abandon,
        ),
        (Interruption::Join, HoldCause::Join, TaskTransition::Cancel),
        (
            Interruption::Timeout(TimeoutOutcome::Abandon),
            HoldCause::Timeout,
            TaskTransition::Abandon,
        ),
        (
            Interruption::Timeout(TimeoutOutcome::Fail),
            HoldCause::Timeout,
            TaskTransition::Fail,
        ),
        (
            ended_by(ExecutionEnd::Replace, Source::Performer),
            HoldCause::ExecutionEnd,
            TaskTransition::Cancel,
        ),
        (
            ended_by(ExecutionEnd::Cancel, Source::Performer),
            HoldCause::ExecutionEnd,
            TaskTransition::Cancel,
        ),
        (
            ended_by(ExecutionEnd::Abandon, Source::Performer),
            HoldCause::ExecutionEnd,
            TaskTransition::Abandon,
        ),
    ];
    for (interruption, cause, verb) in cases {
        assert_eq!(
            (cause, verb),
            hold::outcome(&interruption).unwrap(),
            "{interruption:?}"
        );
    }
}

#[test]
fn a_timeout_that_only_notifies_opens_no_hold() {
    assert!(matches!(
        hold::outcome(&Interruption::Timeout(TimeoutOutcome::Notify)),
        Err(HoldRefusal::NoOutcome)
    ));
}

#[test]
fn a_hold_opens_on_a_persons_started_task_with_its_event() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = hold::open(
        subject(),
        PERSON,
        &TaskState::Suspended,
        &Interruption::Join,
        stamp(1, &now),
    )
    .unwrap();
    assert_eq!(HoldState::Open, opened.hold.state);
    assert_eq!(None, opened.hold.hold_until);
    assert_eq!(None, opened.hold.ended_time);
    assert_eq!("open", json(&opened.event)["change"]["state"]);
    assert_eq!(EventSource::System.as_str(), json(&opened.event)["source"]);
    assert_eq!(uid_json(&opened.hold.uid), json(&opened.event)["target"]);
}

#[test]
fn a_timeout_hold_is_recorded_from_its_timer() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = hold::open(
        subject(),
        PERSON,
        &TaskState::Underway,
        &Interruption::Timeout(TimeoutOutcome::Fail),
        stamp(1, &now),
    )
    .unwrap();
    assert_eq!(EventSource::Timer.as_str(), json(&opened.event)["source"]);
}

#[test]
fn an_exit_hold_ends_by_itself_at_its_hold_after_opening() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = open_exit(Some(five_minutes()), &now);
    assert_eq!(
        Some("2027-01-04T12:05:00Z"),
        opened.hold_until.as_deref().map(|t| t.value.as_str())
    );
}

#[test]
fn a_task_a_system_works_is_not_held() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = hold::open(
        subject(),
        SYSTEM_EHR,
        &TaskState::Underway,
        &Interruption::Join,
        stamp(1, &now),
    );
    assert!(matches!(refused, Err(HoldRefusal::NotHeld)), "{refused:?}");
}

#[test]
fn a_task_nobody_started_is_not_held() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = hold::open(
        subject(),
        PERSON,
        &TaskState::Available,
        &Interruption::Join,
        stamp(1, &now),
    );
    assert!(matches!(refused, Err(HoldRefusal::NotHeld)), "{refused:?}");
}

#[test]
fn the_owner_acknowledges_a_hold_and_its_outcome_applies() {
    let now = at("2027-01-04T12:01:00Z");
    let ended = hold::acknowledge(
        &open_exit(None, &now),
        Answerer::Owner,
        person(),
        None,
        PERSON,
        &TaskState::Underway,
        stamp(2, &now),
    )
    .unwrap();
    assert_eq!(HoldState::Acknowledged, ended.hold.state);
    assert!(ended.hold.ended_time.is_some());
    assert_eq!("acknowledged", json(&ended.event)["change"]["state"]);
    assert_eq!(
        EventSource::Performer.as_str(),
        json(&ended.event)["source"]
    );
    assert_eq!(
        serde_json::to_value(person()).unwrap(),
        json(&ended.event)["actor"]
    );
}

#[test]
fn a_party_with_the_right_to_reassign_acknowledges_a_hold() {
    let now = at("2027-01-04T12:01:00Z");
    let ended = hold::acknowledge(
        &open_exit(None, &now),
        Answerer::Reassigner,
        person(),
        None,
        PERSON,
        &TaskState::Underway,
        stamp(2, &now),
    );
    assert!(ended.is_ok(), "{ended:?}");
}

#[test]
fn a_hold_is_answered_only_by_its_person() {
    let now = at("2027-01-04T12:01:00Z");
    let refused = hold::acknowledge(
        &open_exit(None, &now),
        Answerer::Other,
        person(),
        None,
        PERSON,
        &TaskState::Underway,
        stamp(2, &now),
    );
    assert!(
        matches!(refused, Err(HoldRefusal::NotEntitled)),
        "{refused:?}"
    );
}

#[test]
fn an_ended_hold_is_not_acknowledged_again() {
    let now = at("2027-01-04T12:01:00Z");
    let acknowledged = hold::acknowledge(
        &open_exit(None, &now),
        Answerer::Owner,
        person(),
        None,
        PERSON,
        &TaskState::Underway,
        stamp(2, &now),
    )
    .unwrap()
    .hold;
    let refused = hold::acknowledge(
        &acknowledged,
        Answerer::Owner,
        person(),
        None,
        PERSON,
        &TaskState::Cancelled,
        stamp(3, &now),
    );
    assert!(
        matches!(refused, Err(HoldRefusal::NotOpen(HoldState::Acknowledged))),
        "{refused:?}"
    );
}

#[test]
fn a_hold_on_a_suspended_task_applies_its_outcome_from_suspended() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = hold::open(
        subject(),
        PERSON,
        &TaskState::Suspended,
        &ended_by(ExecutionEnd::Abandon, Source::Performer),
        stamp(1, &now),
    )
    .unwrap()
    .hold;
    let ended = hold::acknowledge(
        &opened,
        Answerer::Owner,
        person(),
        None,
        PERSON,
        &TaskState::Suspended,
        stamp(2, &now),
    )
    .unwrap();
    assert_eq!(
        Some(TaskState::Abandoned),
        ended.applied.map(|applied| applied.to)
    );
}

#[test]
fn a_hold_does_not_expire_before_its_hold_until() {
    let opened = open_exit(Some(five_minutes()), &at("2027-01-04T12:00:00Z"));
    let refused = hold::expire(
        &opened,
        PERSON,
        &TaskState::Underway,
        stamp(2, &at("2027-01-04T12:04:59Z")),
    );
    assert!(matches!(refused, Err(HoldRefusal::NotDue)), "{refused:?}");
}

#[test]
fn a_hold_expires_when_its_hold_until_passes_and_its_outcome_applies() {
    let opened = open_exit(Some(five_minutes()), &at("2027-01-04T12:00:00Z"));
    let ended = hold::expire(
        &opened,
        PERSON,
        &TaskState::Underway,
        stamp(2, &at("2027-01-04T12:05:00Z")),
    )
    .unwrap();
    assert_eq!(HoldState::Expired, ended.hold.state);
    assert_eq!("expired", json(&ended.event)["change"]["state"]);
    assert_eq!(EventSource::Timer.as_str(), json(&ended.event)["source"]);
    assert_eq!(None, json(&ended.event).get("actor"));
    assert_eq!(
        Some(TaskState::Cancelled),
        ended.applied.map(|applied| applied.to)
    );
}

#[test]
fn a_hold_without_hold_until_does_not_expire() {
    let now = at("2027-01-04T12:00:00Z");
    let refused = hold::expire(
        &open_exit(None, &now),
        PERSON,
        &TaskState::Underway,
        stamp(2, &at("2027-01-05T12:00:00Z")),
    );
    assert!(matches!(refused, Err(HoldRefusal::NoExpiry)), "{refused:?}");
}

#[test]
fn a_hold_is_released_when_the_performer_ends_the_task_first() {
    let now = at("2027-01-04T12:00:00Z");
    let opened = open_exit(Some(five_minutes()), &now);
    let ended = hold::release(&opened, stamp(2, &at("2027-01-04T12:02:00Z"))).unwrap();
    assert_eq!(HoldState::Released, ended.hold.state);
    assert_eq!("released", json(&ended.event)["change"]["state"]);
    assert_eq!(None, ended.applied);
    let refused = hold::expire(
        &ended.hold,
        PERSON,
        &TaskState::Completed,
        stamp(3, &at("2027-01-04T12:06:00Z")),
    );
    assert!(
        matches!(refused, Err(HoldRefusal::NotOpen(HoldState::Released))),
        "{refused:?}"
    );
}

// The source and actor of a hold's `hold_opened` event (history rule
// "Attribution").
