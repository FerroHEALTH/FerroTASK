// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The delivery lane of the event subscriptions against an `https` stub
//! endpoint (PROC 2.0.0 draft, `subscribe` and rule R17;
//! `docs/architecture.md` section 11.1): only what happens after the
//! subscription is made, only the event types its filter names, one
//! `EVENT_DELIVERY` per execution in sequence order, a refused delivery
//! tried again until a `2xx` answer, and nothing once the subscription
//! has ended. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "a delivery's body and a history event are JSON on the wire"
)]

use std::sync::Arc;

use axum::http::StatusCode;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::subscription::Deliveries;
use ferrotask_store::event_subscription::{self, NewSubscription};
use ferrotask_store::history::{self, EventTarget};
use ferrotask_store::seal::Kek;
use openehr_proc::draft::proc_2_0::execution::subscription_filter::SubscriptionFilter;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde_json::{Value, json};
use uuid::Uuid;

use reqwest::Method;

use crate::api_e2e::{case, code};
use crate::deploy_e2e::run_sql;
use crate::settings_e2e::{Stores, admitted, stores};

/// The definition the execution runs.
const DEFINITION: &str = "org.example::openEHR-PROC-WORK_PLAN.subscribed.v1.0.0";

/// An event of `class` at `sequence` from the engine, with `fields`.
fn event(class: &str, sequence: i64, fields: &Value) -> ExecutionEvent {
    let mut body = json!({
        "_type": class,
        "sequence": sequence,
        "time": {"_type": "Iso8601_date_time", "value": "2026-12-13T09:30:00Z"},
        "source": "system"
    });
    for (key, value) in fields.as_object().unwrap() {
        body[key] = value.clone();
    }
    serde_json::from_value(body).unwrap()
}

/// A timer that fired on the item `item`, changing no record.
fn occurred(sequence: i64, item: &str) -> ExecutionEvent {
    event(
        "OCCURRENCE_EVENT",
        sequence,
        &json!({"kind": "timer", "item_id": item}),
    )
}

/// Appends `events`, each built for its sequence, to `execution`.
async fn append(stores: &Stores, execution: Uuid, events: &[&dyn Fn(i64) -> ExecutionEvent]) {
    let mut tx = stores.application.pool().begin().await.unwrap();
    for build in events {
        history::append_event(
            &mut tx,
            EventTarget {
                instance_id: execution,
                data_category: history::Category::Named("default"),
                subject: None,
            },
            build,
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

/// A group execution of [`DEFINITION`].
async fn execution(stores: &Stores) -> Uuid {
    let id = Uuid::now_v7();
    run_sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256('{id}'::bytea), 'tp', '{DEFINITION}', '1.0.0', '{id}'::bytea, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             {deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, {deployed_columns}) \
             VALUES ('{id}', sha256('{id}'::bytea), 'group', 'active', '{{}}', {deployed_values})", deploy = crate::support::DEPLOY, deployed_columns = crate::support::DEPLOYED_COLUMNS, deployed_values = crate::support::DEPLOYED_VALUES
        ),
    )
    .await;
    id
}

/// Makes every delivery due now, as the time a retry waits for passing.
async fn due_now(stores: &Stores) {
    run_sql(
        &stores.owner,
        "UPDATE event_delivery SET next_attempt_at = clock_timestamp()".to_owned(),
    )
    .await;
}

/// The sequences of the events of the delivery `body`.
fn sequences(body: &Value) -> Vec<i64> {
    body["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["sequence"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each delivery where it happens"
)]
async fn a_subscription_delivers_each_matching_event_after_it_in_order_until_it_ends() {
    const CASE: &str =
        "a_subscription_delivers_each_matching_event_after_it_in_order_until_it_ends";
    if !admitted(CASE) {
        return;
    }
    let stores = stores().await;
    let peer = crate::https_stub::start(1).await;
    let url = format!("{}/events", peer.base);
    let execution = execution(&stores).await;
    append(
        &stores,
        execution,
        &[&|sequence| occurred(sequence, "before")],
    )
    .await;
    let subscription = Uuid::now_v7();
    let filter: SubscriptionFilter = serde_json::from_value(json!({
        "_type": "SUBSCRIPTION_FILTER",
        "definitions": [{"_type": "DEFINITION_ID", "value": DEFINITION}],
        "event_types": ["OCCURRENCE_EVENT"]
    }))
    .unwrap();
    event_subscription::create(
        stores.application.pool(),
        &NewSubscription {
            id: subscription,
            subscriber: "subscriber-1",
            endpoint: &url,
            filter: &filter,
            covered: Some(&[DEFINITION.to_owned()]),
            subjects: &[],
        },
    )
    .await
    .unwrap();
    append(
        &stores,
        execution,
        &[
            &|sequence| occurred(sequence, "first"),
            &|sequence| {
                event(
                    "RECORD_EVENT",
                    sequence,
                    &json!({
                        "target": {"_type": "HIER_OBJECT_ID", "value": execution.to_string()},
                        "change": {"_type": "WORK_PLAN_EXECUTION", "status": "suspended"}
                    }),
                )
            },
            &|sequence| occurred(sequence, "second"),
        ],
    )
    .await;
    let kek = Arc::new(Kek::new("kek-a", &[0x4b; 32]).unwrap());
    let lane = Deliveries::new(stores.application.clone(), kek, &peer.tls).unwrap();

    assert_eq!(
        0,
        lane.round().await.unwrap(),
        "the endpoint refuses the first delivery"
    );
    assert_eq!(1, peer.posted().len());
    assert_eq!(
        0,
        lane.round().await.unwrap(),
        "a refused delivery waits before it is tried again"
    );
    due_now(&stores).await;
    assert_eq!(1, lane.round().await.unwrap(), "the retry is answered 204");
    let received: Vec<Value> = peer.posted().into_iter().map(|post| post.body).collect();
    assert_eq!(2, received.len(), "{received:?}");
    assert_eq!(
        received[0], received[1],
        "the retry carries the same events"
    );
    let delivered = &received[1];
    assert_eq!("EVENT_DELIVERY", delivered["_type"]);
    assert_eq!(subscription.to_string(), delivered["subscription"]["value"]);
    assert_eq!(execution.to_string(), delivered["execution"]["value"]);
    assert_eq!(
        vec![2, 4],
        sequences(delivered),
        "the events after the subscription, of the types its filter names, in order: {delivered}"
    );

    due_now(&stores).await;
    assert_eq!(0, lane.round().await.unwrap(), "nothing new is delivered");
    append(
        &stores,
        execution,
        &[&|sequence| occurred(sequence, "third")],
    )
    .await;
    assert_eq!(1, lane.round().await.unwrap());
    let third = peer.posted().last().cloned().unwrap().body;
    assert_eq!(vec![5], sequences(&third), "{third}");

    let version: i64 =
        sqlx::query_scalar("SELECT row_version FROM event_subscription WHERE subscription_id = $1")
            .bind(subscription)
            .fetch_one(stores.application.pool())
            .await
            .unwrap();
    event_subscription::end(stores.application.pool(), subscription, version)
        .await
        .unwrap();
    assert!(matches!(
        event_subscription::end(stores.application.pool(), subscription, version + 1).await,
        Err(event_subscription::SubscriptionError::Ended)
    ));
    append(
        &stores,
        execution,
        &[&|sequence| occurred(sequence, "after")],
    )
    .await;
    let before = peer.posted().len();
    assert_eq!(0, lane.round().await.unwrap());
    assert_eq!(
        before,
        peer.posted().len(),
        "an ended subscription delivers nothing"
    );
}

#[tokio::test]
async fn an_event_recorded_while_the_delivery_lane_rests_is_delivered_at_once() {
    const CASE: &str = "an_event_recorded_while_the_delivery_lane_rests_is_delivered_at_once";
    if !admitted(CASE) {
        return;
    }
    let stores = stores().await;
    let peer = crate::https_stub::start(0).await;
    let execution = execution(&stores).await;
    let kek = Arc::new(Kek::new("kek-a", &[0x4b; 32]).unwrap());
    let lane = Deliveries::new(stores.application.clone(), kek, &peer.tls).unwrap();
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let settings = SettingsCache::new(stores.application.clone());
    settings.refresh().await;
    let running = tokio::spawn(lane.run(settings, stopped));
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;

    let filter: SubscriptionFilter = serde_json::from_value(json!({
        "_type": "SUBSCRIPTION_FILTER",
        "definitions": [{"_type": "DEFINITION_ID", "value": DEFINITION}]
    }))
    .unwrap();
    event_subscription::create(
        stores.application.pool(),
        &NewSubscription {
            id: Uuid::now_v7(),
            subscriber: "subscriber-1",
            endpoint: &format!("{}/events", peer.base),
            filter: &filter,
            covered: Some(&[DEFINITION.to_owned()]),
            subjects: &[],
        },
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    append(
        &stores,
        execution,
        &[&|sequence| occurred(sequence, "woken")],
    )
    .await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while peer.posted().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the resting lane delivers within seconds, well before its minute's rest ends"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(vec![1], sequences(&peer.posted()[0].body));
    stop.send(true).unwrap();
    running.await.unwrap();
}

#[tokio::test]
async fn a_subscription_is_made_read_and_ended_through_the_rest_api() {
    const CASE: &str = "a_subscription_is_made_read_and_ended_through_the_rest_api";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    let none = (None, None);
    let subscription = |filter: Value, endpoint: &str| json!({"_type": "SUBSCRIPTION", "filter": filter, "endpoint": endpoint});
    let definitions = json!({
        "_type": "SUBSCRIPTION_FILTER",
        "definitions": [{"_type": "DEFINITION_ID", "value": DEFINITION}]
    });
    let (status, _, refused) = case
        .act(
            None,
            (Method::POST, "/subscription"),
            none,
            Some(&subscription(
                definitions.clone(),
                "http://subscriber.example/events",
            )),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!(
        "P-PARAMETER",
        code(&refused),
        "an endpoint is https: {refused}"
    );
    let unsingle = json!({"_type": "SUBSCRIPTION_FILTER", "from_sequence": 3});
    let (status, _, refused) = case
        .act(
            None,
            (Method::POST, "/subscription"),
            none,
            Some(&subscription(unsingle, "https://subscriber.example/events")),
        )
        .await;
    assert_eq!(
        StatusCode::UNPROCESSABLE_ENTITY,
        status,
        "Inv_from_sequence_single: {refused}"
    );

    let (status, tag, made) = case
        .act(
            None,
            (Method::POST, "/subscription"),
            none,
            Some(&subscription(
                definitions,
                "https://subscriber.example/events",
            )),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{made}");
    assert_eq!("SUBSCRIPTION", made["_type"], "{made}");
    assert!(made["created_time"]["value"].is_string(), "{made}");
    assert!(made.get("ended_time").is_none(), "{made}");
    let path = format!("/subscription/{}", made["uid"]["value"].as_str().unwrap());
    let (status, read_tag, read) = case.act(None, (Method::GET, &path), none, None).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!(tag, read_tag);
    assert_eq!(
        DEFINITION, read["filter"]["definitions"][0]["value"],
        "{read}"
    );

    let (status, _, _) = case.act(None, (Method::DELETE, &path), none, None).await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "an end names the tag it read"
    );
    let (status, _, _) = case
        .act(None, (Method::DELETE, &path), (tag.as_deref(), None), None)
        .await;
    assert_eq!(StatusCode::NO_CONTENT, status);
    let (status, ended_tag, ended) = case.act(None, (Method::GET, &path), none, None).await;
    assert_eq!(StatusCode::OK, status);
    assert!(
        ended["ended_time"]["value"].is_string(),
        "the subscription is kept: {ended}"
    );
    let (status, _, again) = case
        .act(
            None,
            (Method::DELETE, &path),
            (ended_tag.as_deref(), None),
            None,
        )
        .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "a subscription ends once: {again}"
    );
}
