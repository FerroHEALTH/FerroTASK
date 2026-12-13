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

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::http::StatusCode;
use axum::routing::post;
use ferrohealth_server::section::ServerSection;
use ferrotask_server::subscription::Deliveries;
use ferrotask_store::event_subscription::{self, NewSubscription};
use ferrotask_store::history::{self, EventTarget};
use ferrotask_store::seal::Kek;
use openehr_proc::draft::proc_2_0::execution::subscription_filter::SubscriptionFilter;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde_json::{Value, json};
use tempfile::NamedTempFile;
use uuid::Uuid;

use reqwest::Method;

use crate::api_e2e::{case, code};
use crate::deploy_e2e::run as sql;
use crate::settings_e2e::{Stores, admitted, stores};

/// The definition the execution runs.
const DEFINITION: &str = "org.example::openEHR-PROC-WORK_PLAN.subscribed.v1.0.0";

/// An `https` endpoint on the loopback that records every body posted to
/// it and refuses the first `refusals` with `503`.
struct Endpoint {
    url: String,
    received: Arc<Mutex<Vec<Value>>>,
    tls: rustls::ClientConfig,
    _files: (NamedTempFile, NamedTempFile),
    _server: tokio::task::JoinHandle<()>,
}

async fn endpoint(refusals: usize) -> Endpoint {
    let minted = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let certificate = NamedTempFile::new().unwrap();
    std::fs::write(certificate.path(), minted.cert.pem()).unwrap();
    let key = NamedTempFile::new().unwrap();
    std::fs::write(key.path(), minted.signing_key.serialize_pem()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let section: ServerSection = serde_json::from_value(json!({
        "listen": format!("127.0.0.1:{port}"),
        "tls": {
            "certificate_file": certificate.path(),
            "key_file": key.path()
        }
    }))
    .unwrap();
    let received = Arc::new(Mutex::new(Vec::new()));
    let left = Arc::new(AtomicUsize::new(refusals));
    let (seen, refusing) = (Arc::clone(&received), Arc::clone(&left));
    let app = Router::new().route(
        "/events",
        post(move |body: axum::body::Bytes| {
            let (seen, refusing) = (Arc::clone(&seen), Arc::clone(&refusing));
            async move {
                seen.lock()
                    .unwrap()
                    .push(serde_json::from_slice::<Value>(&body).unwrap());
                if refusing
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
                {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::NO_CONTENT
                }
            }
        }),
    );
    let server = tokio::spawn(async move {
        let _served = ferrohealth_server::serve::run(
            listener,
            app,
            &section,
            ferrohealth_health::lifecycle::Lifecycle::default(),
            std::future::pending(),
        )
        .await;
    });
    let mut roots = rustls::RootCertStore::empty();
    roots.add(minted.cert.der().clone()).unwrap();
    Endpoint {
        url: format!("https://localhost:{port}/events"),
        received,
        tls: ferrotask_cdr::adapter::client_tls(roots).unwrap(),
        _files: (certificate, key),
        _server: server,
    }
}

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

/// A context change of `variable`.
fn context(sequence: i64, variable: &str) -> ExecutionEvent {
    event(
        "CONTEXT_EVENT",
        sequence,
        &json!({"variable": variable, "kind": "populated"}),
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
                data_category: "default",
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
    sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256('{id}'::bytea), 'tp', '{DEFINITION}', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record) \
             VALUES ('{id}', sha256('{id}'::bytea), 'group', 'active', '{{}}')"
        ),
    )
    .await;
    id
}

/// Makes every delivery due now, as the time a retry waits for passing.
async fn due_now(stores: &Stores) {
    sql(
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
    let endpoint = endpoint(1).await;
    let execution = execution(&stores).await;
    append(
        &stores,
        execution,
        &[&|sequence| context(sequence, "before")],
    )
    .await;
    let subscription = Uuid::now_v7();
    let filter: SubscriptionFilter = serde_json::from_value(json!({
        "_type": "SUBSCRIPTION_FILTER",
        "definitions": [{"_type": "DEFINITION_ID", "value": DEFINITION}],
        "event_types": ["CONTEXT_EVENT"]
    }))
    .unwrap();
    event_subscription::create(
        stores.application.pool(),
        &NewSubscription {
            id: subscription,
            subscriber: "subscriber-1",
            endpoint: &endpoint.url,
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
            &|sequence| context(sequence, "first"),
            &|sequence| {
                event(
                    "EXECUTION_STATUS_EVENT",
                    sequence,
                    &json!({
                        "target": {"_type": "HIER_OBJECT_ID", "value": execution.to_string()},
                        "from_status": "active", "to_status": "suspended"
                    }),
                )
            },
            &|sequence| context(sequence, "second"),
        ],
    )
    .await;
    let kek = Arc::new(Kek::new("kek-a", &[0x4b; 32]).unwrap());
    let lane = Deliveries::new(stores.application.clone(), kek, &endpoint.tls).unwrap();

    assert_eq!(
        0,
        lane.round().await.unwrap(),
        "the endpoint refuses the first delivery"
    );
    assert_eq!(1, endpoint.received.lock().unwrap().len());
    assert_eq!(
        0,
        lane.round().await.unwrap(),
        "a refused delivery waits before it is tried again"
    );
    due_now(&stores).await;
    assert_eq!(1, lane.round().await.unwrap(), "the retry is answered 204");
    let received = endpoint.received.lock().unwrap().clone();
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
        &[&|sequence| context(sequence, "third")],
    )
    .await;
    assert_eq!(1, lane.round().await.unwrap());
    let third = endpoint.received.lock().unwrap().last().cloned().unwrap();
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
        &[&|sequence| context(sequence, "after")],
    )
    .await;
    let before = endpoint.received.lock().unwrap().len();
    assert_eq!(0, lane.round().await.unwrap());
    assert_eq!(
        before,
        endpoint.received.lock().unwrap().len(),
        "an ended subscription delivers nothing"
    );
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
