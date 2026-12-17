// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The dispatch lane against the store, the reference CDR and an `https`
//! peer (`docs/architecture.md` section 7.6): a `SYSTEM_REQUEST_TASK`
//! that becomes available is marked by the store, and the lane sends a
//! `logistics` operation started by workflow facts alone with its
//! evaluated `input_map`, whose callback finishes the task; a missing
//! operation, or one whose class or signature changed since the approval,
//! keeps the task available with its coded `dispatch_refusal` until the
//! settings change; an operation of another class waits for a person as
//! `needs_person` and sends nothing; and a person's confirmation of a `dispatch` proposal
//! sends exactly its frozen arguments, and nothing while the operation's
//! class differs from the approved one.
//! Each case says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::sync::Arc;

use ferrotask_engine::automation::dispatch::DispatchRefusal;
use ferrotask_engine::condition::armed::Basis;
use ferrotask_engine::condition::context::Origin;
use ferrotask_engine::dispatch::arguments::Arguments;
use ferrotask_engine::moves::proposal::Decider;
use ferrotask_server::api::external::{ExternalError, ExternalRequests};
use ferrotask_server::callback::Identity;
use ferrotask_server::dispatch::Dispatcher;
use ferrotask_store::choice::Deciding;
use ferrotask_store::dispatch;
use ferrotask_store::dispatch_due;
use ferrotask_store::subject::Keyring;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use serde_json::json;
use uuid::Uuid;

use crate::callback_e2e::{
    LAB, body, callbacks, configure_at, dispatch_state, lab_channel, notification, operations,
};
use crate::executing::kek;
use crate::settings_e2e::admitted;
use crate::task_e2e::{Case, case, definition, nurse};

/// The signature the laboratory's `order` operation is declared with.
const SIGNATURE: &str = "order(ward: String) -> ()";

/// Records an approval of the work plan confirming `order` with `class`
/// and `signature`.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn approve(case: &Case, class: &str, signature: &str) {
    let operation = "https://lab.example/orders/order";
    sqlx::query(
        "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, \
         risk_reference, action_classes, operation_signatures, journal_entry, template_hashes) \
         VALUES ($1, 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', $2, $3, \
         decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])",
    )
    .bind(definition().as_slice())
    .bind(json!({ operation: class }))
    .bind(json!({ operation: signature }))
    .execute(case.stores.owner.pool())
    .await
    .unwrap();
}

/// Declares the laboratory's `order` at `endpoint` with its ward input and
/// `class`.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn declare(case: &Case, endpoint: &str, class: &str) {
    operations(
        &case.stores,
        &json!([{
            "name": "order",
            "endpoint": endpoint,
            "class": class,
            "parameters": [{"name": "ward", "type": "String"}]
        }]),
    )
    .await;
}

/// The lane of `case`, sending through `channel` as the service identity.
fn lane(
    case: &Case,
    channel: ferrotask_server::dispatch::HttpChannel,
) -> Dispatcher<ferrotask_cdr::adapter::ItsRestCdr> {
    Dispatcher::new(
        case.stores.application.clone(),
        channel,
        Some(Keyring::opening(
            case.stores.application.pool().clone(),
            Arc::new(kek()),
        )),
        Identity {
            client_id: "ferrotask".to_owned(),
            cdr: case.adapter.clone(),
        },
    )
}

/// The code of the `order` task's `dispatch_refusal`.
async fn refusal(case: &Case) -> Option<String> {
    let (_, task, _) = case.task("order").await;
    task.dispatch_refusal
        .map(|refusal| refusal.defining_code.code_string)
}

#[tokio::test]
async fn a_logistics_call_on_workflow_facts_is_sent_with_its_arguments_and_its_callback_finishes_it()
 {
    if !admitted(
        "a_logistics_call_on_workflow_facts_is_sent_with_its_arguments_and_its_callback_finishes_it",
    ) {
        return;
    }
    Box::pin(sent()).await;
}

/// The body of the sending case.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn sent() {
    let case = Box::pin(case()).await;
    let peer = crate::https_stub::start(0).await;
    let endpoint = format!("{}/orders/order", peer.base);
    configure_at(&case.stores, &endpoint).await;
    declare(&case, &endpoint, "logistics").await;
    approve(&case, "logistics", SIGNATURE).await;
    let (channel, cache, _key) = lab_channel(&case.stores, &peer).await;
    cache.refresh().await;
    let lane = lane(&case, channel);

    assert_eq!(1, lane.round().await.unwrap(), "the order is dispatched");
    let request = peer
        .posted()
        .into_iter()
        .find(|post| post.path == "/orders/order")
        .unwrap();
    assert_eq!("DISPATCH_REQUEST", request.body["_type"]);
    assert_eq!(json!({"ward": "4B"}), request.body["arguments"]);
    let correlation_id: Uuid = request.body["correlation_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let (_, underway, _) = case.task("order").await;
    assert_eq!(TaskState::Underway, underway.state);
    assert_eq!("open", dispatch_state(&case, correlation_id).await);
    assert_eq!(0, lane.round().await.unwrap(), "the mark is gone");

    let (callbacks, _cache) = callbacks(&case).await;
    callbacks
        .accept(
            Some(LAB),
            &body(notification(
                &correlation_id.to_string(),
                CallbackOutcome::Completed,
            )),
        )
        .await
        .unwrap();
    let (_, finished, _) = case.task("order").await;
    assert_eq!(TaskState::Completed, finished.state);
    assert_eq!("closed", dispatch_state(&case, correlation_id).await);
}

#[tokio::test]
async fn a_changed_or_missing_operation_holds_the_task_until_the_settings_change() {
    if !admitted("a_changed_or_missing_operation_holds_the_task_until_the_settings_change") {
        return;
    }
    Box::pin(held()).await;
}

/// The body of the holding case.
async fn held() {
    let case = Box::pin(case()).await;
    let peer = crate::https_stub::start(0).await;
    let endpoint = format!("{}/orders/order", peer.base);
    configure_at(&case.stores, &endpoint).await;
    declare(&case, &endpoint, "logistics").await;
    approve(&case, "logistics", "order() -> ()").await;
    let (channel, cache, _key) = lab_channel(&case.stores, &peer).await;
    cache.refresh().await;
    let lane = lane(&case, channel);

    assert_eq!(0, lane.round().await.unwrap());
    assert_eq!(
        Some("operation_signature_changed"),
        refusal(&case).await.as_deref()
    );
    let (_, available, _) = case.task("order").await;
    assert_eq!(
        TaskState::Available,
        available.state,
        "the task is held available"
    );
    assert_eq!(
        0,
        lane.round().await.unwrap(),
        "a held mark waits for the settings"
    );

    approve(&case, "order", SIGNATURE).await;
    declare(&case, &endpoint, "logistics").await;
    cache.refresh().await;
    assert_eq!(0, lane.round().await.unwrap());
    assert_eq!(
        Some("operation_class_changed"),
        refusal(&case).await.as_deref()
    );

    approve(&case, "logistics", SIGNATURE).await;
    operations(&case.stores, &json!([])).await;
    cache.refresh().await;
    assert_eq!(0, lane.round().await.unwrap());
    assert_eq!(
        Some("operation_undeclared"),
        refusal(&case).await.as_deref()
    );
    assert!(
        peer.posted().iter().all(|post| post.path == "/token"),
        "a held dispatch sends nothing"
    );

    declare(&case, &endpoint, "logistics").await;
    cache.refresh().await;
    assert_eq!(
        1,
        lane.round().await.unwrap(),
        "the settings release the hold"
    );
    let (_, underway, _) = case.task("order").await;
    assert_eq!(TaskState::Underway, underway.state);
    assert_eq!(None, refusal(&case).await);
}

#[tokio::test]
async fn a_settings_change_while_the_lane_rests_releases_the_held_dispatch_at_once() {
    if !admitted("a_settings_change_while_the_lane_rests_releases_the_held_dispatch_at_once") {
        return;
    }
    Box::pin(released()).await;
}

/// Waits up to ten seconds, well inside the lane's minute of rest, for the
/// `order` task of `case` to read as `done` says.
async fn within_seconds(case: &Case, done: impl AsyncFn(&Case) -> bool, what: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done(case).await {
        assert!(std::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// The body of the case of a hold released while the lane rests.
async fn released() {
    let case = Box::pin(case()).await;
    let peer = crate::https_stub::start(0).await;
    let endpoint = format!("{}/orders/order", peer.base);
    configure_at(&case.stores, &endpoint).await;
    approve(&case, "logistics", SIGNATURE).await;
    operations(&case.stores, &json!([])).await;
    let (channel, cache, _key) = lab_channel(&case.stores, &peer).await;
    cache.refresh().await;
    let identity = Identity {
        client_id: "ferrotask".to_owned(),
        cdr: case.adapter.clone(),
    };
    let keyring = Keyring::opening(case.stores.application.pool().clone(), Arc::new(kek()));
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = ferrotask_server::dispatch::start(
        &case.stores.application,
        channel,
        (Some(identity), Some(keyring)),
        stopped,
    );
    within_seconds(
        &case,
        async |case| refusal(case).await.as_deref() == Some("operation_undeclared"),
        "an undeclared operation holds the task",
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;

    declare(&case, &endpoint, "logistics").await;
    cache.refresh().await;
    within_seconds(
        &case,
        async |case| case.task("order").await.1.state == TaskState::Underway,
        "the resting lane sends the released dispatch within seconds",
    )
    .await;
    stop.send(true).unwrap();
    running.await.unwrap();
}

// NOTE: docs/architecture.md section 7.6 (A1, A2a): the engine sends at once only a logistics operation; any other class waits for a person.
#[tokio::test]
async fn a_call_of_another_class_on_workflow_facts_waits_for_a_person_and_sends_nothing() {
    if !admitted("a_call_of_another_class_on_workflow_facts_waits_for_a_person_and_sends_nothing") {
        return;
    }
    Box::pin(needs_person()).await;
}

/// The body of the case of an operation of another class.
async fn needs_person() {
    let case = Box::pin(case()).await;
    let peer = crate::https_stub::start(0).await;
    let endpoint = format!("{}/orders/order", peer.base);
    configure_at(&case.stores, &endpoint).await;
    declare(&case, &endpoint, "order").await;
    approve(&case, "order", SIGNATURE).await;
    let (channel, cache, _key) = lab_channel(&case.stores, &peer).await;
    cache.refresh().await;
    let lane = lane(&case, channel);

    assert_eq!(0, lane.round().await.unwrap(), "nothing is dispatched");
    assert_eq!(Some("needs_person"), refusal(&case).await.as_deref());
    let (_, available, _) = case.task("order").await;
    assert_eq!(
        TaskState::Available,
        available.state,
        "the task waits for a person"
    );
    assert!(
        peer.posted().iter().all(|post| post.path == "/token"),
        "an order is never sent by the engine alone"
    );
}

#[tokio::test]
async fn a_confirmed_dispatch_proposal_sends_its_arguments_and_nothing_once_its_operation_changed()
{
    if !admitted(
        "a_confirmed_dispatch_proposal_sends_its_arguments_and_nothing_once_its_operation_changed",
    ) {
        return;
    }
    Box::pin(confirmed()).await;
}

/// The body of the confirming case.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn confirmed() {
    let case = Box::pin(case()).await;
    let peer = crate::https_stub::start(0).await;
    let endpoint = format!("{}/orders/order", peer.base);
    configure_at(&case.stores, &endpoint).await;
    declare(&case, &endpoint, "logistics").await;
    approve(&case, "order", SIGNATURE).await;
    let (channel, cache, _key) = lab_channel(&case.stores, &peer).await;
    cache.refresh().await;
    let external = ExternalRequests::new(channel, Arc::clone(&cache));
    let (task, _, _) = case.task("order").await;
    let pool = case.stores.application.pool();
    let prepared = dispatch::prepare(pool, task, Some(&case.subject))
        .await
        .unwrap();
    let frozen = ParameterValue {
        name: "ward".to_owned(),
        r#type: "String".to_owned(),
        value: json!("4B"),
    };
    let now = "2026-12-11T09:31:00+00:00[UTC]".parse().unwrap();
    dispatch_due::propose(
        pool,
        &prepared,
        &Arguments {
            parameters: vec![frozen],
            basis: Basis {
                origin: Origin::Patient,
                variables: vec!["ward".to_owned()],
            },
        },
        &now,
        case.recording(),
    )
    .await
    .unwrap();
    let proposal: String = sqlx::query_scalar("SELECT proposal_id FROM proposal")
        .fetch_one(pool)
        .await
        .unwrap();
    let confirm = async || {
        external
            .confirm(
                (&case.stores.application, &case.adapter),
                Deciding {
                    proposal: &proposal,
                    decider: Decider::Performer,
                    actor: &nurse().actor,
                    reason: None,
                    now: &now,
                },
                &nurse(),
                case.recording(),
            )
            .await
    };

    assert!(matches!(
        confirm().await,
        Err(ExternalError::Refused(DispatchRefusal::ClassChanged))
    ));
    assert!(
        peer.posted().iter().all(|post| post.path == "/token"),
        "a refused confirmation sends nothing"
    );
    let state: String = sqlx::query_scalar("SELECT proposal_state FROM proposal")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!("pending", state);

    approve(&case, "logistics", SIGNATURE).await;
    confirm().await.unwrap();
    let request = peer
        .posted()
        .into_iter()
        .find(|post| post.path == "/orders/order")
        .unwrap();
    assert_eq!(json!({"ward": "4B"}), request.body["arguments"]);
    let (_, underway, _) = case.task("order").await;
    assert_eq!(TaskState::Underway, underway.state);
}
