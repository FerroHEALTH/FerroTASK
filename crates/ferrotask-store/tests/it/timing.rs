// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A fired timer's effect and the step after a move, applied through the
//! store (PROC 2.0.0 draft, "Timing and events"): a timeout fails and holds
//! the item's open tasks, an iteration that overran its period records its
//! skipped slots and gates the next one under the service identity, and is
//! refused without one, an exit by timer cancels what was
//! not started and settles its group once the underway work ends, a
//! repeat's `until_condition` ends, continues or defers it and its
//! `ITEM_EVENT` until ends it, and a
//! timer takes effect once across two claimants and never in safe mode.
//! Each case says it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use std::sync::Arc;

use ferrotask_store::execution::{self, Change, Write};
use ferrotask_store::executor::task::Moved;
use ferrotask_store::executor::{self, ExecutorError};
use ferrotask_store::history;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::timer::{self, BatchEffect, ClaimInstant, DueTimer};
use ferrotask_store::timing;
use ferrotask_store::transition::Recording;
use ferrotask_store::unit::{Kept, Unit};
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::containers::Postgres;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde_json::{Value, json};
use sqlx::PgConnection;

use crate::executor::{EXECUTION, activate, create, group, task, work_plan};
use crate::support::{SERVICE, admitted, login_as, migrated, run};

pub(crate) fn recording(key: &SubjectKey) -> Recording<'_> {
    Recording {
        data_category: "default",
        subject: Some(key),
        service: Some(SERVICE),
        keyring: None,
    }
}

/// The party [`SERVICE`] names.
fn service_party() -> PartyProxy {
    serde_json::from_value(json!({"_type": "PARTY_IDENTIFIED", "name": SERVICE})).unwrap()
}

fn instant(text: &str) -> Timestamp {
    text.parse().unwrap()
}

/// A migrated store, its application role, the subject's key, and
/// [`EXECUTION`] of `plan` created and activated at 12:00, with `plan`
/// stored as its artefact's canonical bytes.
pub(crate) async fn activated(plan: &WorkPlan) -> (Store, Store, SubjectKey, Postgres) {
    let (postgres, owner) = migrated().await;
    crate::records::artefact(&owner, plan).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    crate::records::definition(&application).await;
    let key = crate::support::subject_key();
    create(&application, plan, &key).await.unwrap();
    activate(&application, plan, &key).await.unwrap();
    (owner, application, key, postgres)
}

/// The effect the scheduler applies: [`timing::fire`] at `at`.
fn effect(
    key: Arc<SubjectKey>,
    at: Timestamp,
) -> impl for<'a> Fn(
    &'a mut PgConnection,
    &'a mut Kept,
    &'a DueTimer,
    &'a [DueTimer],
) -> BatchEffect<'a, ExecutorError> {
    move |tx, kept, due, _batch| {
        let key = Arc::clone(&key);
        Box::pin(async move {
            let now = at.to_zoned_datetime(TimeZone::UTC);
            let fired =
                timing::fire::fire(tx, kept, &FixtureCdr::default(), due, recording(&key), &now)
                    .await?;
            Ok(Some(serde_json::value::to_raw_value(&fired).unwrap()))
        })
    }
}

/// Fires every timer due at `at` as `claimant`, and returns each fired
/// timer's kind in firing order.
pub(crate) async fn fire(
    store: &Store,
    key: &Arc<SubjectKey>,
    claimant: &str,
    at: &str,
) -> Vec<String> {
    let at = instant(at);
    let mut fired = Vec::new();
    loop {
        let batch = timer::fire_batch(
            store.pool(),
            claimant,
            ClaimInstant::At(at),
            8,
            effect(Arc::clone(key), at),
        )
        .await
        .unwrap();
        if let Some(stopped) = batch.stopped {
            panic!("a timer's effect failed: {stopped:?}");
        }
        if batch.fired.is_empty() {
            return fired;
        }
        fired.extend(batch.fired.into_iter().map(|due| due.kind));
    }
}

/// The task executions of [`EXECUTION`] of `item`, by execution number.
async fn tasks(store: &Store, key: &SubjectKey, item: &str) -> Vec<(TaskExecution, i64)> {
    let mut conn = store.pool().acquire().await.unwrap();
    let mut found: Vec<_> = execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) if task.item_id == item => {
                Some((*task, stored.row_version))
            }
            _ => None,
        })
        .collect();
    found.sort_by_key(|(task, _)| task.execution_number);
    found
}

/// The state of each execution of `item`, by execution number.
pub(crate) async fn states(store: &Store, key: &SubjectKey, item: &str) -> Vec<String> {
    tasks(store, key, item)
        .await
        .into_iter()
        .map(|(task, _)| task.state.as_str().to_owned())
        .collect()
}

/// The state of the group execution of `item`.
pub(crate) async fn group_state(store: &Store, key: &SubjectKey, item: &str) -> String {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::GroupExecution(group) if group.item_id == item => {
                Some(group.state.as_str().to_owned())
            }
            _ => None,
        })
        .unwrap()
}

/// What [`EXECUTION`]'s history records beside plain changes, in order:
/// the kind of each `OCCURRENCE_EVENT`, `hold` for a hold's creation and
/// `iteration` for the creation of a later iteration.
pub(crate) async fn structure(store: &Store, key: &SubjectKey) -> Vec<String> {
    let mut found = Vec::new();
    for event in decoded(store, key).await {
        let change = ferrotask_engine::history::read::change(&event);
        let creates = |class: &str| {
            change.is_some_and(|change| {
                change.get("_type").and_then(Value::as_str) == Some(class)
                    && change.contains_key("uid")
            })
        };
        match &event {
            ExecutionEvent::OccurrenceEvent(occurrence) => {
                found.push(occurrence.kind.as_str().to_owned());
            }
            _ if creates("HOLD") => found.push("hold".to_owned()),
            _ if (creates("TASK_EXECUTION") || creates("GROUP_EXECUTION"))
                && change
                    .and_then(|change| change.get("iteration"))
                    .and_then(Value::as_i64)
                    .is_some_and(|iteration| iteration > 1) =>
            {
                found.push("iteration".to_owned());
            }
            _ => {}
        }
    }
    found
}

/// The actor of the event that created the execution of `item` numbered
/// `number` in [`EXECUTION`]'s history.
async fn created_by(
    store: &Store,
    key: &SubjectKey,
    item: &str,
    number: i32,
) -> Option<PartyProxy> {
    decoded(store, key).await.into_iter().find_map(|event| {
        let change = ferrotask_engine::history::read::change(&event)?;
        (change.get("item_id")? == item
            && change.get("execution_number")? == number
            && change.contains_key("uid"))
        .then(|| match event {
            ExecutionEvent::RecordEvent(event) => event.actor.map(|actor| *actor),
            _ => None,
        })?
    })
}

/// The events of [`EXECUTION`]'s history, in order, opened under `key`.
async fn decoded(store: &Store, key: &SubjectKey) -> Vec<ExecutionEvent> {
    let mut events = Vec::new();
    for row in history::rows(store.pool(), EXECUTION).await.unwrap() {
        let body = match &row.seal_algorithm {
            Some(algorithm) => key
                .open(history::BODY_COLUMN, algorithm, &row.body)
                .unwrap()
                .to_vec(),
            None => row.body.clone(),
        };
        events.extend(history::decode(&row.event_kind, &body).unwrap());
    }
    events
}

/// Moves the task execution of `item` numbered `number` by `verb` into
/// `to` at `at`, as a performer's move, and runs the step after it in the
/// same transaction.
pub(crate) async fn moved(
    store: &Store,
    key: &SubjectKey,
    (item, number): (&str, i32),
    (verb, to, at): (&str, &str, &str),
) {
    moved_as(store, key, (item, number), (verb, to, at), recording(key))
        .await
        .unwrap();
}

/// As [`moved`], recorded as `recording`; the move is committed only when
/// the step after it is applied.
async fn moved_as(
    store: &Store,
    key: &SubjectKey,
    (item, number): (&str, i32),
    (verb, to, at): (&str, &str, &str),
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let (mut task, row_version) = tasks(store, key, item)
        .await
        .into_iter()
        .find(|(task, _)| task.execution_number == number)
        .unwrap();
    let time = json!({"_type": "Iso8601_date_time", "value": at});
    let mut change = json!({"_type": "TASK_EXECUTION", "state": to});
    task.state = serde_json::from_value(json!(to)).unwrap();
    if verb == "commence" {
        task.start_time = Some(Box::new(serde_json::from_value(time.clone()).unwrap()));
        change["start_time"] = time.clone();
    }
    if matches!(to, "completed" | "failed" | "abandoned" | "cancelled") {
        task.end_time = Some(Box::new(serde_json::from_value(time.clone()).unwrap()));
        change["end_time"] = time.clone();
    }
    let event = crate::events::event(
        "TASK_TRANSITION_EVENT",
        0,
        &json!({
            "target": crate::events::id(execution::uuid(&task.uid).unwrap()),
            "transition": verb, "change": change, "time": time
        }),
    );
    let record = ItemExecution::TaskExecution(Box::new(task.clone()));
    let mut tx = store.pool().begin().await.unwrap();
    execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            items: vec![Write::Changed {
                record: &record,
                row_version,
            }],
            ..Change::default()
        },
        crate::records::pending([event]),
        recording,
    )
    .await
    .unwrap();
    let now = instant(at).to_zoned_datetime(TimeZone::UTC);
    executor::task::after_move(
        &mut Unit::new(&mut tx),
        &FixtureCdr::default(),
        &Moved {
            execution_id: EXECUTION,
            task: &task,
            now: &now,
        },
        recording,
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(())
}

fn earliest(task: &TaskExecution) -> Option<Timestamp> {
    task.earliest_start
        .as_deref()
        .map(|at| at.value.parse().unwrap())
}

/// A plan of one task `dose` repeated four times, a period of six hours
/// apart.
fn every_six_hours() -> WorkPlan {
    work_plan(&group("body", "parallel", &[six_hourly("dose")]))
}

/// Task `id` repeated four times, a period of six hours apart.
fn six_hourly(id: &str) -> Value {
    let mut dose = task(id);
    dose["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "max_count": 4,
        "period": {"_type": "Iso8601_duration", "value": "PT6H"},
        "parallel": false,
        "instance_is_focus": false
    });
    dose
}

pub(crate) fn timeout(after: &str, outcome: &str) -> Value {
    json!({
        "_type": "TIMEOUT_SPEC",
        "after": {"_type": "Iso8601_duration", "value": after},
        "outcome": outcome
    })
}

#[tokio::test]
async fn a_fired_timeout_fails_the_tasks_nobody_started_and_holds_a_started_one() {
    if !admitted("a_fired_timeout_fails_the_tasks_nobody_started_and_holds_a_started_one") {
        return;
    }
    let mut body = group("body", "parallel", &[task("check"), task("dose")]);
    body["timeout"] = timeout("PT1H", "fail");
    let plan = work_plan(&body);
    let (_owner, application, key, _postgres) = activated(&plan).await;
    let key = Arc::new(key);
    moved(
        &application,
        &key,
        ("dose", 1),
        ("commence", "underway", "2027-01-04T12:20:00Z"),
    )
    .await;

    assert!(
        fire(&application, &key, "replica", "2027-01-04T12:59:00Z")
            .await
            .is_empty(),
        "nothing is due before the bound"
    );
    assert_eq!(
        vec!["timeout".to_owned()],
        fire(&application, &key, "replica", "2027-01-04T13:00:00Z").await
    );
    assert_eq!(vec!["failed"], states(&application, &key, "check").await);
    assert_eq!(
        vec!["underway"],
        states(&application, &key, "dose").await,
        "a person's started task is held, never ended at once"
    );
    let holds: Vec<String> = sqlx::query_scalar(
        "SELECT record ->> 'outcome' FROM hold WHERE execution_id = $1 AND hold_state = 'open'",
    )
    .bind(EXECUTION)
    .fetch_all(application.pool())
    .await
    .unwrap();
    assert_eq!(vec!["fail".to_owned()], holds);
    assert_eq!(vec!["timer", "hold"], structure(&application, &key).await);
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_overrun_iteration_skips_its_slots_and_gates_the_next_one() {
    if !admitted("an_overrun_iteration_skips_its_slots_and_gates_the_next_one") {
        return;
    }
    let (_owner, application, key, _postgres) = activated(&every_six_hours()).await;
    let key = Arc::new(key);
    moved(
        &application,
        &key,
        ("dose", 1),
        ("commence", "underway", "2027-01-04T12:30:00Z"),
    )
    .await;
    moved(
        &application,
        &key,
        ("dose", 1),
        ("finish", "completed", "2027-01-05T01:00:00Z"),
    )
    .await;

    let created = tasks(&application, &key, "dose").await;
    assert_eq!(
        2,
        created.len(),
        "the end of iteration 1 creates iteration 2"
    );
    let next = &created[1].0;
    assert_eq!(Some(2), next.iteration);
    assert_eq!(
        Some(instant("2027-01-05T01:00:00Z")),
        earliest(next),
        "an overrun delays the next iteration to the end of the last"
    );
    assert_eq!(
        "available",
        next.state.as_str(),
        "a gate already passed opens at once"
    );
    assert_eq!(
        vec!["slot_skipped", "slot_skipped", "iteration"],
        structure(&application, &key).await,
        "the 18:00 and 00:00 slots iteration 1 overran are skipped, never made up"
    );
    assert_eq!(
        Some(service_party()),
        created_by(&application, &key, "dose", 2).await,
        "the engine creates the next iteration as the service identity, named by its client_id"
    );

    moved(
        &application,
        &key,
        ("dose", 2),
        ("commence", "underway", "2027-01-05T01:10:00Z"),
    )
    .await;
    moved(
        &application,
        &key,
        ("dose", 2),
        ("finish", "completed", "2027-01-05T01:30:00Z"),
    )
    .await;
    let third = tasks(&application, &key, "dose").await[2].0.clone();
    assert_eq!("planned", third.state.as_str());
    assert_eq!(
        Some(instant("2027-01-05T07:10:00Z")),
        earliest(&third),
        "an iteration that ends in time gates the next one a period after its start"
    );
    assert!(
        fire(&application, &key, "replica", "2027-01-05T07:00:00Z")
            .await
            .is_empty(),
        "the gate holds before its instant"
    );
    assert_eq!(
        vec!["earliest_start".to_owned()],
        fire(&application, &key, "replica", "2027-01-05T07:10:00Z").await
    );
    assert_eq!(
        vec!["completed", "completed", "available"],
        states(&application, &key, "dose").await,
        "the gate's timer makes iteration 3 available"
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_next_iteration_arms_its_item_s_timeout() {
    if !admitted("the_next_iteration_arms_its_item_s_timeout") {
        return;
    }
    let mut dose = six_hourly("dose");
    dose["timeout"] = timeout("PT8H", "fail");
    let plan = work_plan(&group("body", "parallel", &[dose]));
    let (_owner, application, key, _postgres) = activated(&plan).await;
    let key = Arc::new(key);
    moved(
        &application,
        &key,
        ("dose", 1),
        ("commence", "underway", "2027-01-04T12:10:00Z"),
    )
    .await;
    moved(
        &application,
        &key,
        ("dose", 1),
        ("finish", "completed", "2027-01-04T12:30:00Z"),
    )
    .await;
    let next = tasks(&application, &key, "dose").await[1].0.clone();
    assert_eq!(Some(2), next.iteration);
    assert_eq!(
        Some(instant("2027-01-04T20:30:00Z")),
        next.due_time
            .as_deref()
            .map(|due| due.value.parse().unwrap()),
        "the iteration's timeout runs from its creation"
    );
    assert_eq!(
        vec!["earliest_start".to_owned()],
        fire(&application, &key, "replica", "2027-01-04T18:10:00Z").await
    );
    assert_eq!(
        vec!["timeout".to_owned()],
        fire(&application, &key, "replica", "2027-01-04T20:30:00Z").await,
        "the iteration's timeout was armed when it was created"
    );
    assert_eq!(
        vec!["completed", "failed", "planned"],
        states(&application, &key, "dose").await,
        "the timeout fails iteration 2, whose end creates iteration 3"
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_iteration_s_end_is_refused_without_a_service_identity_to_create_the_next_under() {
    if !admitted(
        "an_iteration_s_end_is_refused_without_a_service_identity_to_create_the_next_under",
    ) {
        return;
    }
    let (_owner, application, key, _postgres) = activated(&every_six_hours()).await;
    moved(
        &application,
        &key,
        ("dose", 1),
        ("commence", "underway", "2027-01-04T12:30:00Z"),
    )
    .await;
    let unattributed = Recording {
        service: None,
        ..recording(&key)
    };
    assert!(
        matches!(
            moved_as(
                &application,
                &key,
                ("dose", 1),
                ("finish", "completed", "2027-01-04T13:00:00Z"),
                unattributed,
            )
            .await,
            Err(ExecutorError::NoServiceIdentity)
        ),
        "no next iteration is created on nobody's account"
    );
    assert_eq!(
        vec!["underway"],
        states(&application, &key, "dose").await,
        "the refused step rolls the move back with it"
    );
}

/// A plan of one task `dose` repeated at most four times, each iteration
/// gated at the end of the last, whose repeat carries `bound` under `name`,
/// beside a task `wean`, with the Boolean context variable `stop`.
fn bounded(name: &str, bound: &Value) -> WorkPlan {
    let mut dose = task("dose");
    dose["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "max_count": 4,
        "parallel": false,
        "instance_is_focus": false
    });
    dose["repeat"][name] = bound.clone();
    let mut definition =
        serde_json::to_value(work_plan(&group("body", "parallel", &[dose, task("wean")]))).unwrap();
    definition["context"].as_array_mut().unwrap().push(json!({
        "_type": "LOCAL_VARIABLE", "name": "stop", "type": "Boolean", "patient_derived": false
    }));
    serde_json::from_value(definition).unwrap()
}

/// A plan whose `dose` repeat ends once `stop` is true.
fn until_stopped() -> WorkPlan {
    bounded(
        "until_condition",
        &json!({"_type": "CONTEXT_EXPRESSION", "expression": "$stop", "type": "Boolean"}),
    )
}

/// Sets `stop` of [`EXECUTION`] to `state`, with `value` when present.
pub(crate) async fn stop(store: &Store, key: &SubjectKey, state: &str, value: Option<bool>) {
    let mut json = json!({
        "_type": "CONTEXT_VALUE",
        "uid": {"_type": "HIER_OBJECT_ID", "value": "6f1c2d3e-0000-4000-8000-000000000001::stop"},
        "work_plan_execution": {"_type": "HIER_OBJECT_ID", "value": EXECUTION.to_string()},
        "variable": "stop",
        "state": state,
        "as_of": {"_type": "Iso8601_date_time", "value": "2027-01-04T12:10:00Z"}
    });
    if let Some(value) = value {
        json["value"] = json!(value);
    }
    let value: ContextValue = serde_json::from_value(json).unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            values: vec![&value],
            ..Change::default()
        },
        vec![
            ferrotask_engine::history::value_set(
                ferrotask_engine::history::Header::at(
                    value.as_of.clone(),
                    ferrotask_engine::history::Attribution::system(),
                ),
                &value,
            )
            .unwrap(),
        ],
        recording(key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// Starts and finishes iteration 1 of `dose`.
pub(crate) async fn first_dose(store: &Store, key: &SubjectKey) {
    moved(
        store,
        key,
        ("dose", 1),
        ("commence", "underway", "2027-01-04T12:30:00Z"),
    )
    .await;
    moved(
        store,
        key,
        ("dose", 1),
        ("finish", "completed", "2027-01-04T13:00:00Z"),
    )
    .await;
}

#[tokio::test]
async fn a_true_until_condition_ends_the_repeat() {
    if !admitted("a_true_until_condition_ends_the_repeat") {
        return;
    }
    let (_owner, application, key, _postgres) = activated(&until_stopped()).await;
    stop(&application, &key, "present", Some(true)).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed"],
        states(&application, &key, "dose").await,
        "an until_condition that is True ends the repeat before a further iteration"
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_false_until_condition_lets_the_next_iteration_start() {
    if !admitted("a_false_until_condition_lets_the_next_iteration_start") {
        return;
    }
    let (_owner, application, key, _postgres) = activated(&until_stopped()).await;
    stop(&application, &key, "present", Some(false)).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed", "available"],
        states(&application, &key, "dose").await,
        "an until_condition that is False lets iteration 2 start at its gate"
    );
}

#[tokio::test]
async fn an_absent_driven_until_condition_lets_the_next_iteration_start() {
    if !admitted("an_absent_driven_until_condition_lets_the_next_iteration_start") {
        return;
    }
    let (_owner, application, key, _postgres) = activated(&until_stopped()).await;
    stop(&application, &key, "absent", None).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed", "available"],
        states(&application, &key, "dose").await,
        "an until_condition over data not recorded counts as not true"
    );
}

#[tokio::test]
async fn an_unknown_until_condition_defers_the_next_iteration() {
    if !admitted("an_unknown_until_condition_defers_the_next_iteration") {
        return;
    }
    let (_owner, application, key, _postgres) = activated(&until_stopped()).await;
    stop(&application, &key, "unknown", None).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed"],
        states(&application, &key, "dose").await,
        "an until_condition that is unknown creates no further iteration while it stays unknown"
    );
    assert!(
        !structure(&application, &key)
            .await
            .iter()
            .any(|kind| kind == "iteration"),
        "a deferred iteration records no creation"
    );
}

#[tokio::test]
async fn an_item_event_until_ends_the_repeat_at_the_end_of_its_open_iteration() {
    if !admitted("an_item_event_until_ends_the_repeat_at_the_end_of_its_open_iteration") {
        return;
    }
    let plan = bounded(
        "until",
        &json!({"_type": "ITEM_EVENT", "item_id": "wean", "states": ["completed"]}),
    );
    let (_owner, application, key, _postgres) = activated(&plan).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed", "available"],
        states(&application, &key, "dose").await,
        "before its until occurs the repeat runs on"
    );
    moved(
        &application,
        &key,
        ("wean", 1),
        ("commence", "underway", "2027-01-04T13:10:00Z"),
    )
    .await;
    moved(
        &application,
        &key,
        ("wean", 1),
        ("finish", "completed", "2027-01-04T13:20:00Z"),
    )
    .await;
    moved(
        &application,
        &key,
        ("dose", 2),
        ("commence", "underway", "2027-01-04T13:30:00Z"),
    )
    .await;
    moved(
        &application,
        &key,
        ("dose", 2),
        ("finish", "completed", "2027-01-04T14:00:00Z"),
    )
    .await;
    assert_eq!(
        vec!["completed", "completed"],
        states(&application, &key, "dose").await,
        "no iteration starts after the ITEM_EVENT until occurred"
    );
    assert_eq!(
        1_i64,
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM occurrence WHERE mark = 'until'")
            .fetch_one(application.pool())
            .await
            .unwrap(),
        "the until is recorded once, in the scope of the iteration open when it occurred"
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_exit_by_timer_cancels_what_was_not_started_and_settles_with_the_underway_work() {
    if !admitted("an_exit_by_timer_cancels_what_was_not_started_and_settles_with_the_underway_work")
    {
        return;
    }
    let mut inner = group("ward", "parallel", &[task("a"), task("b")]);
    inner["exit"] = json!({
        "_type": "EXIT_SPEC",
        "events": [{"_type": "DURATION_EVENT", "duration": {"_type": "Iso8601_duration", "value": "PT2H"}}],
        "interrupting": false,
        "outcome": "cancelled",
        "confirmation": "none"
    });
    let plan = work_plan(&group("body", "parallel", &[inner]));
    let (_owner, application, key, _postgres) = activated(&plan).await;
    let key = Arc::new(key);
    moved(
        &application,
        &key,
        ("b", 1),
        ("commence", "underway", "2027-01-04T12:30:00Z"),
    )
    .await;

    assert_eq!(
        vec!["exit/0".to_owned()],
        fire(&application, &key, "replica", "2027-01-04T14:00:00Z").await
    );
    assert_eq!(vec!["cancelled"], states(&application, &key, "a").await);
    assert_eq!(
        vec!["underway"],
        states(&application, &key, "b").await,
        "a non-interrupting exit leaves underway work to finish"
    );
    assert_ne!(
        "cancelled",
        group_state(&application, &key, "ward").await,
        "the group waits on its underway work"
    );

    moved(
        &application,
        &key,
        ("b", 1),
        ("finish", "completed", "2027-01-04T14:30:00Z"),
    )
    .await;
    assert_eq!("cancelled", group_state(&application, &key, "ward").await);
    assert_eq!(vec!["timer", "exit"], structure(&application, &key).await);
    let waiting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM occurrence WHERE mark LIKE 'exit/%'")
            .fetch_one(application.pool())
            .await
            .unwrap();
    assert_eq!(0, waiting, "a settled exit waits no more");
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_fired_timer_takes_effect_once_across_claimants_and_never_in_safe_mode() {
    if !admitted("a_fired_timer_takes_effect_once_across_claimants_and_never_in_safe_mode") {
        return;
    }
    let mut check = task("check");
    check["timeout"] = timeout("PT1H", "abandon");
    let plan = work_plan(&group("body", "parallel", &[check]));
    let (owner, application, key, _postgres) = activated(&plan).await;
    let key = Arc::new(key);
    run(
        &owner,
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq, \
         entered_by) VALUES ('entered', 1, decode(repeat('a1', 32), 'hex'), 0, 0, 'replica')",
    )
    .await
    .unwrap();
    assert!(
        fire(&application, &key, "replica-1", "2027-01-04T13:00:00Z")
            .await
            .is_empty(),
        "no timer fires in safe mode"
    );
    assert_eq!(vec!["available"], states(&application, &key, "check").await);
    run(
        &owner,
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, lifted_by, lifted_at) \
         VALUES ('lifted', 2, decode(repeat('a2', 32), 'hex'), 'approver', clock_timestamp())",
    )
    .await
    .unwrap();

    let (one, other) = tokio::join!(
        fire(&application, &key, "replica-1", "2027-01-04T13:00:00Z"),
        fire(&application, &key, "replica-2", "2027-01-04T13:00:00Z")
    );
    assert_eq!(1, one.len() + other.len(), "one claimant fires the timeout");
    assert_eq!(vec!["abandoned"], states(&application, &key, "check").await);
    assert_eq!(
        vec!["timer"],
        structure(&application, &key).await,
        "the effect is written once"
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}
