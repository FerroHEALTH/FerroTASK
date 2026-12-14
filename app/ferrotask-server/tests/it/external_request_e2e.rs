// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An external request as the performer's own dispatch, and a system
//! call's outputs, against the store, the reference CDR and an `https`
//! peer (`docs/architecture.md` section 7.6): a performer's start of an
//! `EXTERNAL_REQUEST_TASK` posts it to the organisation's endpoint under
//! the organisation's credentials, and its callback finishes the task; an organisation the setting no longer
//! configures refuses the start and leaves the task available; a completing callback binds its outputs
//! through `output_map` and an undeclared one is refused. Each case says
//! it skipped and returns at once without `FERROTASK_E2E=1`.

use ferrotask_engine::automation::load::Organisation;
use ferrotask_server::api::external::{ExternalError, ExternalRequests, Starting};
use ferrotask_server::callback::{OutputRefusal, Refusal};
use ferrotask_server::dispatch::Addressee;
use ferrotask_store::execution;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use serde_json::json;
use uuid::Uuid;

use crate::callback_e2e::{
    LAB, RADIOLOGY, body, callbacks, channel_to, configure_at, dispatch_state, dispatched,
    notification, operations, systems,
};
use crate::settings_e2e::admitted;
use crate::task_e2e::{Case, EXECUTION, case, nurse};

/// Declares the radiology organisation at `endpoint`, or none.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn radiology(case: &Case, endpoint: Option<&str>) {
    let organisations = endpoint.map_or_else(
        || json!([]),
        |endpoint| {
            json!([{"namespace": "local", "id": "radiology", "endpoint": endpoint,
                "client_id": RADIOLOGY}])
        },
    );
    systems(&case.stores, &json!([]), &organisations).await;
}

/// The performer's start of the `refer` task through `external`.
async fn start(case: &Case, external: &ExternalRequests) -> Result<(), ExternalError> {
    let (task, _, expected) = case.task("refer").await;
    let now = "2026-12-11T09:31:00+00:00[UTC]".parse().unwrap();
    external
        .start(
            (&case.stores.application, &case.adapter),
            &Starting {
                task,
                expected,
                by: &nurse(),
                now: &now,
            },
            case.recording(),
        )
        .await
        .map(|_| ())
}

#[tokio::test]
async fn a_performer_s_start_of_an_external_request_posts_it_and_its_callback_finishes_it() {
    if !admitted("a_performer_s_start_of_an_external_request_posts_it_and_its_callback_finishes_it")
    {
        return;
    }
    Box::pin(posted()).await;
}

/// The body of the posting case.
async fn posted() {
    let case = Box::pin(case()).await;
    let peer = crate::https_stub::start(0).await;
    configure_at(&case.stores, "https://lab.example/orders/order").await;
    radiology(&case, Some(&format!("{}/requests", peer.base))).await;
    let addressee = Addressee::Organisation(Organisation {
        namespace: "local".to_owned(),
        id: "radiology".to_owned(),
    });
    let (channel, cache, _key) = channel_to(&case.stores, &peer, addressee).await;
    cache.refresh().await;
    let external = ExternalRequests::new(channel, cache);

    start(&case, &external).await.unwrap();
    let request = peer
        .posted()
        .into_iter()
        .find(|post| post.path == "/requests")
        .unwrap();
    assert_eq!("DISPATCH_REQUEST", request.body["_type"]);
    assert_eq!("radiology request", request.body["request_kind"]["value"]);
    assert!(request.authorization.unwrap().starts_with("Bearer "));
    let correlation_id: Uuid = request.body["correlation_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let (_, underway, _) = case.task("refer").await;
    assert_eq!(TaskState::Underway, underway.state);
    assert_eq!("open", dispatch_state(&case, correlation_id).await);

    let (callbacks, _cache) = callbacks(&case).await;
    callbacks
        .accept(
            Some(RADIOLOGY),
            &body(notification(
                &correlation_id.to_string(),
                CallbackOutcome::Completed,
            )),
        )
        .await
        .unwrap();
    let (_, finished, _) = case.task("refer").await;
    assert_eq!(TaskState::Completed, finished.state);
}

#[tokio::test]
async fn an_external_request_to_an_organisation_no_longer_configured_is_refused() {
    if !admitted("an_external_request_to_an_organisation_no_longer_configured_is_refused") {
        return;
    }
    Box::pin(held()).await;
}

/// The body of the refused case.
async fn held() {
    let case = Box::pin(case()).await;
    let peer = crate::https_stub::start(0).await;
    configure_at(&case.stores, "https://lab.example/orders/order").await;
    radiology(&case, None).await;
    let addressee = Addressee::Organisation(Organisation {
        namespace: "local".to_owned(),
        id: "radiology".to_owned(),
    });
    let (channel, cache, _key) = channel_to(&case.stores, &peer, addressee).await;
    cache.refresh().await;
    let external = ExternalRequests::new(channel, cache);

    assert!(matches!(
        start(&case, &external).await,
        Err(ExternalError::NoEndpoint)
    ));
    let (_, available, _) = case.task("refer").await;
    assert_eq!(TaskState::Available, available.state);
    assert_eq!(
        None, available.dispatch_refusal,
        "a person's refused start is no refusal of the engine's dispatch"
    );
    assert!(peer.posted().is_empty(), "nothing is posted");
}

#[tokio::test]
async fn a_completing_callback_binds_its_declared_outputs_and_refuses_an_undeclared_one() {
    if !admitted("a_completing_callback_binds_its_declared_outputs_and_refuses_an_undeclared_one") {
        return;
    }
    Box::pin(outputs()).await;
}

/// The body of the outputs case.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn outputs() {
    let case = Box::pin(case()).await;
    configure_at(&case.stores, "https://lab.example/orders/order").await;
    operations(
        &case.stores,
        &json!([{"name": "order", "endpoint": "https://lab.example/orders/order",
            "class": "logistics", "outputs": [{"name": "code", "type": "String"}]}]),
    )
    .await;
    let correlation_id = dispatched(&case).await.to_string();
    let (callbacks, _cache) = callbacks(&case).await;

    let mut undeclared = body(notification(&correlation_id, CallbackOutcome::Completed));
    undeclared.outputs = Some(serde_json::from_value(json!({"other": "A1"})).unwrap());
    assert!(matches!(
        callbacks.accept(Some(LAB), &undeclared).await,
        Err(Refusal::Output(OutputRefusal::Outputs(_)))
    ));
    let (_, underway, _) = case.task("order").await;
    assert_eq!(
        TaskState::Underway,
        underway.state,
        "a refused callback moves nothing"
    );

    let mut reported = body(notification(&correlation_id, CallbackOutcome::Completed));
    reported.outputs = Some(serde_json::from_value(json!({"code": "A1"})).unwrap());
    callbacks.accept(Some(LAB), &reported).await.unwrap();
    let (_, finished, _) = case.task("order").await;
    assert_eq!(TaskState::Completed, finished.state);
    let mut conn = case.stores.application.pool().acquire().await.unwrap();
    let values = execution::values(&mut conn, EXECUTION, Some(&case.subject))
        .await
        .unwrap();
    let code = values
        .iter()
        .find(|value| value.variable == "result_code")
        .unwrap();
    assert_eq!(Some(&json!("A1")), code.value.as_deref());
}
