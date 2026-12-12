// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The events an item waits for that are no timers (PROC 2.0.0 draft,
//! "Events"): an `ITEM_EVENT` on a move and at arming, a notification
//! admitted only by its event's `from`, and a moved appointment's timers.

#![expect(
    clippy::disallowed_types,
    reason = "the definition members are built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::arm::events::{
    self, NotifyRefusal, Poster, Waiting, appointment_moved, at_arming, item_events, until_occurs,
};
use ferrotask_engine::arm::{Appointments, Slot, Specs, Timeline, Timer};
use ferrotask_engine::history::Attribution;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::appointment_event::AppointmentEvent;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::{Value, json};

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn now() -> ZonedDateTime {
    at("2027-01-04T12:00:00Z").in_tz("UTC").unwrap()
}

fn code(code: &str) -> Value {
    json!({"_type": "DV_CODED_TEXT", "value": code, "defining_code": {
        "_type": "CODE_PHRASE",
        "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
        "code_string": code
    }})
}

fn coded(value: &str) -> DvCodedText {
    serde_json::from_value(code(value)).unwrap()
}

fn waiting_on(events: &Value) -> PlanItem {
    serde_json::from_value(json!({
        "_type": "PERFORMABLE_TASK",
        "id": "escalate",
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": "escalate"},
        "required": true,
        "start": {"_type": "START_SPEC", "events": events, "override": "prohibited", "confirmation": "none"}
    }))
    .unwrap()
}

fn repeat_until(until: &Value) -> RepeatSpec {
    serde_json::from_value(json!({
        "_type": "REPEAT_SPEC",
        "until": until,
        "parallel": false,
        "instance_is_focus": false
    }))
    .unwrap()
}

#[test]
fn a_repeat_s_item_event_until_occurs_on_a_named_state_only() {
    let repeat =
        repeat_until(&json!({"_type": "ITEM_EVENT", "item_id": "wean", "states": ["completed"]}));
    assert!(until_occurs(&repeat, "wean", &TaskState::Completed));
    assert!(!until_occurs(&repeat, "wean", &TaskState::Failed));
    assert!(!until_occurs(&repeat, "other", &TaskState::Completed));
    let timer = repeat_until(&json!({
        "_type": "DURATION_EVENT",
        "duration": {"_type": "Iso8601_duration", "value": "P1D"}
    }));
    assert!(
        !until_occurs(&timer, "wean", &TaskState::Completed),
        "a timer until occurs by its timer"
    );
}

#[test]
fn an_item_event_occurs_on_a_named_state_only() {
    let item =
        waiting_on(&json!([{"_type": "ITEM_EVENT", "item_id": "send", "states": ["failed"]}]));
    let specs = Specs::of(&item);
    assert_eq!(
        vec![Slot::Start(0)],
        item_events(&specs, "send", &TaskState::Failed)
    );
    assert_eq!(
        Vec::<Slot>::new(),
        item_events(&specs, "send", &TaskState::Completed)
    );
    assert_eq!(
        Vec::<Slot>::new(),
        item_events(&specs, "other", &TaskState::Failed)
    );
    assert_eq!(
        vec![Slot::Start(0)],
        at_arming(&specs, &|id| (id == "send").then_some(TaskState::Failed))
    );
    assert_eq!(
        Vec::<Slot>::new(),
        at_arming(&specs, &|_| Some(TaskState::Underway))
    );
}

fn notifier() -> Attribution {
    Attribution::new(
        EventSource::Notification,
        Some(PartyProxy::PartySelf(PartySelf { external_ref: None })),
    )
    .unwrap()
}

fn poster(roles: &[DvCodedText]) -> Poster<'_> {
    Poster {
        roles,
        function: None,
        location: None,
        organisation: None,
        party: None,
    }
}

#[test]
fn a_notification_occurs_only_for_a_poster_its_from_admits() {
    let item = waiting_on(&json!([{
        "_type": "NOTIFICATION_EVENT",
        "kind": code("arrived"),
        "from": {"_type": "PERFORMER_SPEC", "roles": [code("nurse")]}
    }]));
    let record = HierObjectId::new("6f1d2a3b-0000-4000-8000-000000000001").unwrap();
    let waiting = [Waiting {
        record: &record,
        item_id: "escalate",
        specs: Specs::of(&item),
        party: None,
    }];
    let porter = [coded("porter")];
    assert_eq!(
        Err(NotifyRefusal::NotAllowed),
        events::notify(
            &coded("arrived"),
            &poster(&porter),
            notifier(),
            None,
            &waiting,
            &now()
        )
        .map(|_| ())
    );
    let nurse = [coded("nurse")];
    let notified = events::notify(
        &coded("arrived"),
        &poster(&nurse),
        notifier(),
        None,
        &waiting,
        &now(),
    )
    .unwrap();
    assert_eq!(
        vec![(record.clone(), "escalate".to_owned(), Slot::Start(0))],
        notified.occurred
    );
    let other = events::notify(
        &coded("left"),
        &poster(&porter),
        notifier(),
        None,
        &waiting,
        &now(),
    )
    .unwrap();
    assert_eq!(
        Vec::<(HierObjectId, String, Slot)>::new(),
        other.occurred,
        "no item waits for the kind"
    );
    let none = events::notify(
        &coded("arrived"),
        &poster(&porter),
        notifier(),
        None,
        &[],
        &now(),
    )
    .unwrap();
    assert_eq!(
        Vec::<(HierObjectId, String, Slot)>::new(),
        none.occurred,
        "recorded, and nothing occurs"
    );
}

#[derive(Debug)]
struct At(Timestamp);

impl Appointments for At {
    fn point(&self, _event: &AppointmentEvent) -> Option<Timestamp> {
        Some(self.0)
    }
}

#[test]
fn a_moved_appointment_gives_its_events_new_instants() {
    let item = waiting_on(&json!([
        {"_type": "APPOINTMENT_EVENT",
         "appointment": {"_type": "CONTEXT_EXPRESSION", "expression": "visit", "type": "OBJECT_REF"},
         "point": "start",
         "offset": {"_type": "Iso8601_duration", "value": "-PT1H"}},
        {"_type": "DURATION_EVENT", "duration": {"_type": "Iso8601_duration", "value": "PT1H"}}
    ]));
    let timeline = Timeline::new(
        TimeZone::get("Europe/Amsterdam").unwrap(),
        at("2027-01-04T12:00:00Z"),
    );
    let moved = appointment_moved(
        &Specs::of(&item),
        at("2027-01-04T12:00:00Z"),
        &timeline,
        &At(at("2027-01-04T17:00:00Z")),
        &|_| true,
    )
    .unwrap();
    assert_eq!(
        vec![Timer {
            slot: Slot::Start(0),
            due: at("2027-01-04T16:00:00Z")
        }],
        moved,
        "only the appointment's slot is armed again"
    );
}
