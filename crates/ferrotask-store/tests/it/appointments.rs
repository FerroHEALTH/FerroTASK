// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Appointments a scheduling system reports through `notify` (PROC 2.0.0
//! draft, `APPOINTMENT_EVENT` and rule E21): a set appointment arms the
//! events that name it, a moved one moves their timers, a cancelled one
//! disarms them, a timer already fired is left as it is, and an item
//! reached after the report arms at the reported point. Each case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the definition and the appointment are built as canonical JSON, the wire seam of the generated model"
)]

use std::sync::Arc;

use ferrotask_engine::arm::events::Poster;
use ferrotask_engine::history::Attribution;
use ferrotask_engine::phase::Supplied;
use ferrotask_store::appointment::{self, Points, Report};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::timing::notify::{self, Notification};
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use serde_json::{Value, json};

use crate::executor::{EXECUTION, activate, create_with, group, nurse, recording, task, work_plan};
use crate::support::{admitted, login_as, migrated};

fn visit() -> Value {
    json!({
        "_type": "OBJECT_REF", "namespace": "scheduling", "type": "APPOINTMENT",
        "id": {"_type": "GENERIC_ID", "value": "visit-1", "scheme": "local"}
    })
}

/// A task `prepare` that starts an hour before the start of the appointment
/// `clinic_visit` names.
fn prepare() -> Value {
    let mut item = task("prepare");
    item["start"] = json!({
        "_type": "START_SPEC",
        "events": [{
            "_type": "APPOINTMENT_EVENT",
            "appointment": {"_type": "CONTEXT_EXPRESSION", "expression": "clinic_visit", "type": "OBJECT_REF"},
            "point": "start",
            "offset": {"_type": "Iso8601_duration", "value": "-PT1H"}
        }],
        "override": "prohibited",
        "confirmation": "none"
    });
    item
}

/// The plan of `body`, with the parameter `clinic_visit`.
fn plan(body: &Value) -> WorkPlan {
    let mut definition = serde_json::to_value(work_plan(body)).unwrap();
    definition["context"].as_array_mut().unwrap().push(json!({
        "_type": "PARAMETER_VARIABLE", "name": "clinic_visit", "type": "OBJECT_REF",
        "patient_derived": false, "is_mandatory": true
    }));
    serde_json::from_value(definition).unwrap()
}

fn parameters() -> Vec<Supplied> {
    vec![
        Supplied {
            name: "target_volume".to_owned(),
            r#type: "Integer".to_owned(),
            value: json!(500),
        },
        Supplied {
            name: "clinic_visit".to_owned(),
            r#type: "OBJECT_REF".to_owned(),
            value: visit(),
        },
    ]
}

/// A migrated store's application role with [`EXECUTION`] of `plan`
/// activated at noon, and the subject's key.
async fn running(plan: &WorkPlan) -> (Store, SubjectKey, impl Sized + use<>) {
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    create_with(&store, plan, &key, &parameters())
        .await
        .unwrap();
    activate(&store, plan, &key).await.unwrap();
    (store, key, (postgres, owner))
}

/// Posts the `kind` notification for the appointment with `start`, or a
/// cancellation with none.
async fn report(store: &Store, key: &SubjectKey, kind: &str, start: Option<&str>) {
    let coded = serde_json::from_value(json!({
        "_type": "DV_CODED_TEXT", "value": kind,
        "defining_code": {"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": kind}
    }))
    .unwrap();
    let appointment: ObjectRef = serde_json::from_value(visit()).unwrap();
    let report = Report {
        appointment,
        points: start.map(|start| Points {
            start: start.parse().unwrap(),
            end: None,
        }),
    };
    let attribution = Attribution::new(EventSource::Notification, Some(nurse().actor)).unwrap();
    notify::notify(
        store.pool(),
        &FixtureCdr::default(),
        EXECUTION,
        Notification {
            kind: &coded,
            poster: Poster {
                roles: &[],
                function: None,
                location: None,
                organisation: None,
                party: None,
            },
            attribution: &attribution,
            reason: None,
            appointment: Some(&report),
        },
        &"2027-01-04T12:30:00Z[UTC]".parse().unwrap(),
        recording(key),
    )
    .await
    .unwrap();
}

/// The armed `start/0` timers of [`EXECUTION`]: each one's due instant and
/// whether it fired.
async fn armed(store: &Store) -> Vec<(String, bool)> {
    sqlx::query_as(
        "SELECT to_char(due_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), fired_at IS NOT NULL \
         FROM timer WHERE execution_id = $1 AND kind = 'start/0' AND disarmed_at IS NULL ORDER BY due_at",
    )
    .bind(EXECUTION)
    .fetch_all(store.pool())
    .await
    .unwrap()
}

fn due(at: &str, fired: bool) -> Vec<(String, bool)> {
    vec![(at.to_owned(), fired)]
}

#[tokio::test]
async fn a_reported_appointment_arms_moves_and_disarms_the_events_that_name_it() {
    if !admitted("a_reported_appointment_arms_moves_and_disarms_the_events_that_name_it") {
        return;
    }
    let plan = plan(&group("body", "parallel", &[prepare()]));
    let (store, key, _containers) = running(&plan).await;
    assert_eq!(
        Vec::<(String, bool)>::new(),
        armed(&store).await,
        "an appointment never reported arms nothing"
    );
    report(&store, &key, appointment::SET, Some("2027-01-04T15:00:00Z")).await;
    assert_eq!(due("2027-01-04T14:00:00Z", false), armed(&store).await);
    report(
        &store,
        &key,
        appointment::MOVED,
        Some("2027-01-04T17:00:00Z"),
    )
    .await;
    assert_eq!(
        due("2027-01-04T16:00:00Z", false),
        armed(&store).await,
        "the moved appointment's event fires at the new instant only"
    );
    report(&store, &key, appointment::CANCELLED, None).await;
    assert_eq!(
        Vec::<(String, bool)>::new(),
        armed(&store).await,
        "a cancelled appointment's event is disarmed"
    );
}

#[tokio::test]
async fn a_timer_already_fired_is_left_as_it_is_when_its_appointment_moves() {
    if !admitted("a_timer_already_fired_is_left_as_it_is_when_its_appointment_moves") {
        return;
    }
    let plan = plan(&group("body", "parallel", &[prepare()]));
    let (store, key, _containers) = running(&plan).await;
    let key = Arc::new(key);
    report(&store, &key, appointment::SET, Some("2027-01-04T15:00:00Z")).await;
    let fired = crate::timing::fire(&store, &key, "replica", "2027-01-04T14:00:00Z").await;
    assert_eq!(vec!["start/0".to_owned()], fired);
    report(
        &store,
        &key,
        appointment::MOVED,
        Some("2027-01-04T17:00:00Z"),
    )
    .await;
    assert_eq!(
        due("2027-01-04T14:00:00Z", true),
        armed(&store).await,
        "the fired timer stays, and no second one is armed"
    );
}

#[tokio::test]
async fn an_item_reached_after_the_report_arms_at_the_reported_point() {
    if !admitted("an_item_reached_after_the_report_arms_at_the_reported_point") {
        return;
    }
    let plan = plan(&group("body", "sequential", &[task("first"), prepare()]));
    let (store, key, _containers) = running(&plan).await;
    report(&store, &key, appointment::SET, Some("2027-01-04T15:00:00Z")).await;
    assert_eq!(
        Vec::<(String, bool)>::new(),
        armed(&store).await,
        "nothing waits for the appointment before its item is reached"
    );
    crate::timing::moved(
        &store,
        &key,
        ("first", 1),
        ("cancel", "cancelled", "2027-01-04T12:45:00Z"),
    )
    .await;
    assert_eq!(due("2027-01-04T14:00:00Z", false), armed(&store).await);
}
