// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Callbacks against the store and the reference CDR (PROC 2.0.0 draft,
//! `CALLBACK_NOTIFICATION` and rule E11; `docs/architecture.md` sections
//! 7.6, 9.4 and 11.1): a system task dispatched under a correlation id, its
//! callbacks over `POST /callback_notification` behind the guard, each
//! authenticated as the client of a configured system, matched by the
//! correlation id alone and accepted only from the system the dispatch
//! went to, and its output committed with the callback that finishes it.
//! With the CDR's authentication on, a callback's template and entries are
//! read under the scopes the lane asks for. Each case says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::sync::Arc;

use ferrohealth_smart::client::assertion::{AssertionKey, jwk_set};
use ferrohealth_smart::client::outbound::OutboundClient;
use ferrohealth_smart::config::ServerTls;
use ferrohealth_smart::config::endpoint::EndpointSection;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_engine::dispatch::exchange::{Dispatches, send};
use ferrotask_engine::dispatch::{Channel, CorrelationId, Receipt, Request};
use ferrotask_engine::execution::{Act, Ending, Work};
use ferrotask_engine::lifecycle::Commits;
use ferrotask_operator_api::settings::Group;
use ferrotask_server::callback::{Body, Callbacks, Identity, Refusal, routes};
use ferrotask_server::config::Config;
use ferrotask_server::dispatch::{Addressee, Cancellations, HttpChannel};
use ferrotask_server::settings::migrate;
use ferrotask_server::settings::service::Committed;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::smart::Smart;
use ferrotask_server::smart::guard::{Roster, guard};
use ferrotask_server::smart::honours::Honours;
use ferrotask_server::task;
use ferrotask_store::dispatch::{self, Sender, Sending};
use ferrotask_store::executor;
use ferrotask_store::subject::Keyring;
use ferrotask_testkit::seed::{Seeder, TEMPLATE_ID, note};
use http::StatusCode;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::callback_notification::CallbackNotification;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use serde_json::json;
use uuid::Uuid;

use crate::executing::kek;
use crate::https_stub::TOKEN;
use crate::settings_e2e::{Stores, admin, admitted, deviates_on_ehrbase, service, version};
use crate::smart::{Claims, ISSUER, PUBLIC, ml_dsa};
use crate::task_e2e::{Case, EXECUTION, at, case, nurse};

/// The client of the laboratory, the system the dispatch goes to.
pub(crate) const LAB: &str = "lab-client";

/// The client of a configured organisation the dispatch does not go to.
pub(crate) const RADIOLOGY: &str = "radiology-client";

/// The scope every callback needs.
const SCOPE: &str = "system/task-*.u";

/// The laboratory, which takes every dispatch.
struct Lab;

#[derive(Debug, thiserror::Error)]
#[error("the laboratory is down")]
struct Down;

impl Channel for Lab {
    type Error = Down;

    fn send(&self, _request: &Request) -> impl Future<Output = Result<Receipt, Down>> + Send {
        std::future::ready(Ok(Receipt::default()))
    }

    fn cancel(&self, _id: &CorrelationId) -> impl Future<Output = Result<(), Down>> + Send {
        std::future::ready(Ok(()))
    }
}

/// Configures the laboratory the work plan's `order` task calls and the
/// radiology organisation, through a second administrator's approval.
async fn configure(case: &Case) {
    configure_at(&case.stores, "https://lab.example/orders/order").await;
}

/// Configures the laboratory as [`configure`] does, its `order` operation
/// at `endpoint`.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(crate) async fn configure_at(stores: &Stores, endpoint: &str) {
    migrate::run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    operations(
        stores,
        &json!([{"name": "order", "endpoint": endpoint, "class": "logistics"}]),
    )
    .await;
}

/// Declares `operations` as the laboratory's, beside the radiology
/// organisation, through a second administrator's approval where the
/// change needs one.
#[expect(
    clippy::disallowed_types,
    reason = "the systems setting is written as its JSON, the wire seam of the settings"
)]
pub(crate) async fn operations(stores: &Stores, operations: &serde_json::Value) {
    systems(
        stores,
        operations,
        &json!([{
            "namespace": "local",
            "id": "radiology",
            "endpoint": "https://radiology.example/requests",
            "client_id": RADIOLOGY
        }]),
    )
    .await;
}

/// Declares `operations` as the laboratory's and `organisations`, through
/// a second administrator's approval where the change needs one.
#[expect(
    clippy::disallowed_types,
    reason = "the systems setting is written as its JSON, the wire seam of the settings"
)]
pub(crate) async fn systems(
    stores: &Stores,
    operations: &serde_json::Value,
    organisations: &serde_json::Value,
) {
    let settings = service(stores, false);
    let current = version(&stores.application, Group::Systems).await;
    let value = json!({
        "services": [{
            "name": "https://lab.example/orders",
            "client_id": LAB,
            "operations": operations
        }],
        "organisations": organisations
    });
    // NOTE: docs/architecture.md section 25.11: removing a declaration is the safe direction and applies at once.
    match settings
        .propose(&admin("a1"), Group::Systems, current, &value.to_string())
        .await
        .unwrap()
    {
        Committed::Proposed { proposal } => {
            settings.approve(&admin("a2"), proposal).await.unwrap();
        }
        Committed::Approved { .. } => {}
        other => panic!("a systems change is proposed or applied, not {other:?}"),
    }
}

/// Dispatches the `order` task through the laboratory and returns its
/// correlation id.
pub(crate) async fn dispatched(case: &Case) -> Uuid {
    dispatched_through(case, &Lab).await
}

/// Dispatches the `order` task through `channel` and returns its
/// correlation id.
async fn dispatched_through<C: Channel + Sync>(case: &Case, channel: &C) -> Uuid {
    let (id, _, _) = case.task("order").await;
    let pool = case.stores.application.pool();
    let prepared = dispatch::prepare(pool, id, Some(&case.subject))
        .await
        .unwrap();
    assert_eq!(TaskState::Available, prepared.task.state);
    assert_eq!(
        Sender::Operation {
            service: "https://lab.example/orders".to_owned(),
            operation: "order".to_owned(),
        },
        prepared.sender
    );
    let correlation_id = Uuid::now_v7();
    let request = Request {
        correlation_id: CorrelationId::new(correlation_id.to_string()),
        task_execution: prepared.task.uid.clone(),
        target: prepared.dispatchable.target().clone(),
        arguments: Vec::new(),
        proposal: None,
    };
    let made = send(
        channel,
        &mut Dispatches::default(),
        &prepared.dispatchable,
        &prepared.task.state,
        (&request, None),
    )
    .await
    .unwrap();
    if let Some(failure) = &made.failure {
        panic!("the dispatch was not made: {failure:?}");
    }
    let now = "2026-12-11T09:31:00+00:00[UTC]".parse().unwrap();
    dispatch::sent(
        pool,
        &case.adapter,
        &Sending {
            prepared: &prepared,
            correlation_id,
            dispatched: &made,
            confirms: None,
            now: &now,
        },
        case.recording(),
    )
    .await
    .unwrap();
    correlation_id
}

/// The callback service of `case`, acting as the service identity, with
/// the settings it reads the systems from.
pub(crate) async fn callbacks(case: &Case) -> (Arc<Callbacks<ItsRestCdr>>, Arc<SettingsCache>) {
    let cache = SettingsCache::new(case.stores.application.clone());
    cache.refresh().await;
    let callbacks = Arc::new(Callbacks::new(
        case.stores.application.clone(),
        Arc::clone(&cache),
        Some(Keyring::opening(
            case.stores.application.pool().clone(),
            Arc::new(kek()),
        )),
        Some(Identity {
            client_id: "ferrotask".to_owned(),
            cdr: case.adapter.clone(),
        }),
    ));
    (callbacks, cache)
}

pub(crate) fn notification(correlation_id: &str, outcome: CallbackOutcome) -> CallbackNotification {
    CallbackNotification {
        correlation_id: correlation_id.to_owned(),
        outcome,
        time: Iso8601DateTime {
            value: "2026-12-11T09:40:00Z".to_owned(),
        },
        business_status: None,
        entries: None,
        reason: None,
    }
}

pub(crate) fn body(notification: CallbackNotification) -> Body {
    Body {
        notification,
        output: None,
        outputs: None,
    }
}

/// The history rows of the case's execution.
async fn history(case: &Case) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM history WHERE instance_id = $1")
        .bind(EXECUTION)
        .fetch_one(case.stores.owner.pool())
        .await
        .unwrap()
}

/// The state of the dispatch `correlation_id`.
pub(crate) async fn dispatch_state(case: &Case, correlation_id: Uuid) -> String {
    sqlx::query_scalar("SELECT dispatch_state FROM dispatch WHERE correlation_id = $1")
        .bind(correlation_id)
        .fetch_one(case.stores.owner.pool())
        .await
        .unwrap()
}

/// An access token of the client `client_id` holding `scope`.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn token(key: &AssertionKey, client_id: &str, scope: &str) -> String {
    let now = jiff::Timestamp::now().as_second();
    let claims = json!({
        "iss": ISSUER, "sub": client_id, "client_id": client_id, "aud": PUBLIC,
        "iat": now, "exp": now + 600,
        "jti": format!("{client_id}-{}", jiff::Timestamp::now().as_nanosecond()),
        "scope": scope,
    });
    key.sign("at+jwt", &claims).unwrap()
}

/// The callback route of `case` behind the guard, trusting `key`, a bare
/// `system/task-*` honoured for the systems of its settings; returns its
/// URL.
async fn serve(case: &Case, key: &AssertionKey) -> (String, tempfile::TempDir) {
    let (callbacks, cache) = callbacks(case).await;
    let dir = tempfile::tempdir().unwrap();
    let jwks = dir.path().join("jwks.json");
    std::fs::File::create(&jwks)
        .unwrap()
        .write_all(jwk_set(&[key]).to_string().as_bytes())
        .unwrap();
    let text = format!(
        "[auth]\nadministrator_claim = \"ferrotask-admin\"\npublic_url = \"{PUBLIC}\"\n\
         [auth.issuer.main]\nissuer = \"{ISSUER}\"\njwks_file = \"{}\"\n",
        jwks.display()
    );
    let config = Config::from_sources(Some(&text), &BTreeMap::new()).unwrap();
    let smart = Smart::new(&config.auth.resolve().unwrap())
        .unwrap()
        .with_honours(Honours::new(None, Some(cache)));
    let roles: Arc<dyn Roster> = Arc::new(Claims::default());
    let app = guard(routes(callbacks), &smart, roles, "");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (
        format!("http://{address}/ferrotask/rest/openehr/v1/callback_notification"),
        dir,
    )
}

/// Posts `body` as the client `client_id`, or with no token.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn post(url: &str, key: &AssertionKey, client_id: Option<&str>, body: &Body) -> StatusCode {
    let json = json!({
        "notification": serde_json::to_value(&body.notification).unwrap(),
        "output": body.output,
    });
    let request = reqwest::Client::new().post(url).json(&json);
    let request = match client_id {
        Some(client_id) => request.bearer_auth(token(key, client_id, SCOPE)),
        None => request,
    };
    request.send().await.unwrap().status()
}

#[tokio::test]
async fn a_callback_is_matched_by_its_correlation_id_and_accepted_only_from_its_target() {
    if !admitted("a_callback_is_matched_by_its_correlation_id_and_accepted_only_from_its_target") {
        return;
    }
    Box::pin(matched()).await;
}

/// The body of the matching case.
async fn matched() {
    let case = Box::pin(case()).await;
    configure(&case).await;
    let correlation_id = dispatched(&case).await;
    let (_, underway, row_version) = case.task("order").await;
    assert_eq!(TaskState::Underway, underway.state);
    assert_eq!(Some(correlation_id.to_string()), underway.correlation_id);
    assert_eq!("open", dispatch_state(&case, correlation_id).await);
    let key = ml_dsa("pq-1");
    let (url, _keys) = serve(&case, &key).await;
    let id = correlation_id.to_string();
    let accepted = body(notification(&id, CallbackOutcome::Accepted));
    let recorded = history(&case).await;

    assert_eq!(
        StatusCode::UNAUTHORIZED,
        post(&url, &key, None, &accepted).await,
        "an unauthenticated callback"
    );
    assert_eq!(
        StatusCode::FORBIDDEN,
        post(&url, &key, Some("stranger"), &accepted).await,
        "a client no system or organisation has"
    );
    // NOTE: PROC 2.0.0 draft, rule E11: an id FerroTASK never issued names no dispatch.
    let unknown = body(notification(
        &Uuid::now_v7().to_string(),
        CallbackOutcome::Completed,
    ));
    assert_eq!(
        StatusCode::NOT_FOUND,
        post(&url, &key, Some(LAB), &unknown).await
    );
    let not_a_uuid = body(notification("c-1", CallbackOutcome::Completed));
    assert_eq!(
        StatusCode::NOT_FOUND,
        post(&url, &key, Some(LAB), &not_a_uuid).await
    );
    // NOTE: docs/architecture.md section 7.6: a configured sender other than the dispatch's
    // target is refused as one that names no dispatch.
    let completed = body(notification(&id, CallbackOutcome::Completed));
    assert_eq!(
        StatusCode::NOT_FOUND,
        post(&url, &key, Some(RADIOLOGY), &completed).await,
        "another configured sender"
    );
    assert_eq!(
        recorded,
        history(&case).await,
        "a refused callback is recorded nowhere"
    );
    let (_, unchanged, unchanged_version) = case.task("order").await;
    assert_eq!(
        (underway.clone(), row_version),
        (unchanged, unchanged_version)
    );

    assert_eq!(
        StatusCode::NO_CONTENT,
        post(&url, &key, Some(LAB), &accepted).await
    );
    let (_, still, _) = case.task("order").await;
    assert_eq!(TaskState::Underway, still.state, "accepted moves nothing");
    assert_eq!(
        recorded + 1,
        history(&case).await,
        "its dispatch event only"
    );

    let mut output = completed.clone();
    output.output = Some(case.flat.clone());
    assert_eq!(
        StatusCode::NO_CONTENT,
        post(&url, &key, Some(LAB), &output).await
    );
    let (_, finished, _) = case.task("order").await;
    assert_eq!(TaskState::Completed, finished.state);
    assert_eq!("closed", dispatch_state(&case, correlation_id).await);
    let key_value = task::key(EXECUTION, &finished, task::OUTPUT)
        .unwrap()
        .value();
    let points: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commit_point WHERE commit_key = $1 AND commit_state = 'intent'",
    )
    .bind(&key_value)
    .fetch_one(case.stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(1, points, "the output is the task's commit point");
    assert_eq!(
        StatusCode::NOT_FOUND,
        post(&url, &key, Some(LAB), &completed).await,
        "an ended dispatch takes no callback"
    );
}

#[tokio::test]
async fn a_callback_after_the_wait_ended_or_outside_the_task_s_ehr_is_refused() {
    const CASE: &str = "a_callback_after_the_wait_ended_or_outside_the_task_s_ehr_is_refused";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase answers 500 for a version of a composition it does not hold (#1501).
    deviates_on_ehrbase(&[1501], CASE, Box::pin(ended())).await;
}

/// The body of the ended wait case.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn ended() {
    let case = Box::pin(case()).await;
    configure(&case).await;
    let correlation_id = dispatched(&case).await;
    let (callbacks, _cache) = callbacks(&case).await;
    let id = correlation_id.to_string();
    let recorded = history(&case).await;

    let mut elsewhere = notification(&id, CallbackOutcome::Completed);
    let entry: LocatableRef = serde_json::from_value(json!({
        "_type": "LOCATABLE_REF", "namespace": "local", "type": "OBSERVATION",
        "id": {"_type": "OBJECT_VERSION_ID",
            "value": "0a0b0c0d-0000-4000-8000-000000000001::ferroehr.test::1"}
    }))
    .unwrap();
    elsewhere.entries = Some(vec![entry]);
    let refused = callbacks.accept(Some(LAB), &body(elsewhere)).await;
    assert!(matches!(refused, Err(Refusal::Entries)), "{refused:?}");
    let mut early = body(notification(&id, CallbackOutcome::InProgress));
    early.output = Some(case.flat.clone());
    assert!(
        matches!(
            callbacks.accept(Some(LAB), &early).await,
            Err(Refusal::Output(_))
        ),
        "an output comes only with a completed outcome"
    );
    assert_eq!(recorded, history(&case).await, "nothing recorded");

    let (caller, at) = (nurse(), at());
    executor::ending::end(
        case.stores.application.pool(),
        EXECUTION,
        &Ending::Cancel,
        &|_| (Work::Dispatch, Commits::ToEhr),
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        case.recording(),
    )
    .await
    .unwrap();
    let (_, cancelled, _) = case.task("order").await;
    assert_eq!(TaskState::Cancelled, cancelled.state);
    assert_eq!("closed", dispatch_state(&case, correlation_id).await);
    assert!(
        matches!(
            callbacks
                .accept(
                    Some(LAB),
                    &body(notification(&id, CallbackOutcome::Completed))
                )
                .await,
            Err(Refusal::NoOpenDispatch)
        ),
        "the end of the wait closes the dispatch"
    );
}

// NOTE: PROC 2.0.0 draft, REST binding, UPDATE_TASK_TRANSITION.composition: a completed callback names no entry of a version that is not complete.
#[tokio::test]
async fn a_completed_callback_with_an_entry_of_a_draft_is_refused_and_an_operator_sees_it() {
    const CASE: &str =
        "a_completed_callback_with_an_entry_of_a_draft_is_refused_and_an_operator_sees_it";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase stores a draft as a finished version (#1511).
    deviates_on_ehrbase(&[1511], CASE, Box::pin(refused_with_a_draft())).await;
}

/// The body of the refused callback case.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn refused_with_a_draft() {
    let case = Box::pin(case()).await;
    let draft = Seeder::new(case.cdr.base_url())
        .unwrap()
        .draft(&case.ehr, None, &note(1))
        .await
        .unwrap();
    configure(&case).await;
    let correlation_id = dispatched(&case).await;
    let (callbacks, _cache) = callbacks(&case).await;
    let recorded = history(&case).await;
    let noted = async || {
        let mut conn = case.stores.application.pool().acquire().await.unwrap();
        ferrotask_store::execution::attention::noted(&mut conn, &[EXECUTION])
            .await
            .unwrap()
            .remove(&EXECUTION)
    };
    assert_eq!(None, noted().await);
    let mut finished = notification(&correlation_id.to_string(), CallbackOutcome::Completed);
    finished.entries = Some(vec![
        serde_json::from_value(json!({
            "_type": "LOCATABLE_REF", "namespace": "local", "type": "COMPOSITION",
            "id": {"_type": "OBJECT_VERSION_ID", "value": draft.as_str()}
        }))
        .unwrap(),
    ]);
    let refused = callbacks.accept(Some(LAB), &body(finished)).await;
    assert!(matches!(refused, Err(Refusal::Unfinished)), "{refused:?}");
    assert_eq!(recorded, history(&case).await, "a refusal is no history");
    assert_eq!("open", dispatch_state(&case, correlation_id).await);
    let seen = noted().await.expect("an operator sees the refusal");
    assert_eq!(
        ("callback_refused", Some("P-COMMIT"), Some("order")),
        (
            seen.condition.as_str(),
            seen.refusal.as_deref(),
            seen.item_id.as_deref()
        )
    );
    assert!(seen.since.is_some(), "since when");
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
    assert_eq!(None, noted().await, "the task waits no more");
}

#[tokio::test]
async fn a_dispatch_reaches_its_endpoint_and_its_owed_cancellation_follows() {
    if !admitted("a_dispatch_reaches_its_endpoint_and_its_owed_cancellation_follows") {
        return;
    }
    Box::pin(over_the_wire()).await;
}

/// The body of the wire case.
async fn over_the_wire() {
    let case = Box::pin(case()).await;
    let peer = crate::https_stub::start(0).await;
    configure_at(&case.stores, &format!("{}/orders/order", peer.base)).await;
    let (channel, _cache, _key) = lab_channel(&case.stores, &peer).await;

    let correlation_id = dispatched_through(&case, &channel).await;
    let posted = peer.posted();
    let request = posted
        .iter()
        .find(|post| post.path == "/orders/order")
        .unwrap();
    assert_eq!(Some(format!("Bearer {TOKEN}")), request.authorization);
    assert_eq!("DISPATCH_REQUEST", request.body["_type"]);
    assert_eq!(correlation_id.to_string(), request.body["correlation_id"]);
    assert_eq!("order", request.body["operation"]);
    assert_eq!(
        "https://ferrotask.example/ferrotask/rest/openehr/v1/callback_notification",
        request.body["callback"]
    );
    assert_eq!("open", dispatch_state(&case, correlation_id).await);

    let (caller, at) = (nurse(), at());
    executor::ending::end(
        case.stores.application.pool(),
        EXECUTION,
        &Ending::Cancel,
        &|_| (Work::Dispatch, Commits::ToEhr),
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        case.recording(),
    )
    .await
    .unwrap();
    assert_eq!("owed", cancel_state(&case, correlation_id).await);

    let lane = Cancellations::new(case.stores.application.clone(), channel);
    peer.refuse(1);
    assert_eq!(
        0,
        lane.round().await.unwrap(),
        "the target refuses the first try"
    );
    let (attempts, failure): (i32, Option<String>) = sqlx::query_as(
        "SELECT cancel_attempts, cancel_failure FROM dispatch WHERE correlation_id = $1",
    )
    .bind(correlation_id)
    .fetch_one(case.stores.application.pool())
    .await
    .unwrap();
    assert_eq!(1, attempts);
    assert!(failure.unwrap().contains("503"), "the failure is recorded");
    sqlx::query("UPDATE dispatch SET cancel_next_at = clock_timestamp() WHERE correlation_id = $1")
        .bind(correlation_id)
        .execute(case.stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        1,
        lane.round().await.unwrap(),
        "the retry reaches the target"
    );
    assert_eq!("delivered", cancel_state(&case, correlation_id).await);
    let cancellation = peer.posted().last().cloned().unwrap();
    assert_eq!("/orders/order", cancellation.path);
    assert_eq!("DISPATCH_CANCELLATION", cancellation.body["_type"]);
    assert_eq!(
        correlation_id.to_string(),
        cancellation.body["correlation_id"]
    );
    assert_eq!(
        0,
        lane.round().await.unwrap(),
        "a delivered cancellation is sent once"
    );
}

/// The cancellation state of the dispatch `correlation_id`.
async fn cancel_state(case: &Case, correlation_id: Uuid) -> String {
    sqlx::query_scalar("SELECT cancel_state FROM dispatch WHERE correlation_id = $1")
        .bind(correlation_id)
        .fetch_one(case.stores.application.pool())
        .await
        .unwrap()
}

/// The channel to the laboratory at `peer` under its client credentials,
/// over the settings of `case`, with the settings it reads and the key file
/// its client signs with.
pub(crate) async fn lab_channel(
    stores: &Stores,
    peer: &crate::https_stub::Peer,
) -> (HttpChannel, Arc<SettingsCache>, tempfile::NamedTempFile) {
    channel_to(
        stores,
        peer,
        Addressee::Service("https://lab.example/orders".to_owned()),
    )
    .await
}

/// The channel to `addressee` at `peer` under its client credentials, over
/// the settings of `case`, with the settings it reads and the key file its
/// client signs with.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(crate) async fn channel_to(
    stores: &Stores,
    peer: &crate::https_stub::Peer,
    addressee: Addressee,
) -> (HttpChannel, Arc<SettingsCache>, tempfile::NamedTempFile) {
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    let key = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        key.path(),
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65)
            .unwrap()
            .serialize_pem(),
    )
    .unwrap();
    let endpoint: EndpointSection = serde_json::from_value(json!({
        "url": peer.base,
        "tls": {"trust_roots_file": peer.roots_file()},
        "retry": {"max_attempts": 1},
        "credentials": {"oauth": {
            "token_endpoint": format!("{}/token", peer.base),
            "client_id": "ferrotask-at-lab",
            "client_auth": "private_key_jwt",
            "private_key_file": key.path(),
            "assertion_alg": "ML-DSA-65"
        }}
    }))
    .unwrap();
    let client =
        OutboundClient::build_sharing_tls(&endpoint, "credentials.systems.endpoint", &ServerTls)
            .unwrap();
    let channel = HttpChannel::new(
        (stores.application.clone(), Arc::clone(&cache)),
        BTreeMap::from([(addressee, client)]),
        "https://ferrotask.example/ferrotask/rest/openehr/v1/callback_notification",
    );
    (channel, cache, key)
}

#[tokio::test]
async fn a_callback_with_an_entry_and_an_output_is_taken_at_a_cdr_that_judges_scopes() {
    const CASE: &str =
        "a_callback_with_an_entry_and_an_output_is_taken_at_a_cdr_that_judges_scopes";
    if !admitted(CASE) {
        return;
    }
    Box::pin(judged(CASE)).await;
}

/// The body of the case `name` at a CDR with authentication on.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn judged(name: &str) {
    let mut case = Box::pin(case()).await;
    let written = Seeder::new(case.cdr.base_url())
        .unwrap()
        .commit(&case.ehr, &note(1))
        .await
        .unwrap();
    configure(&case).await;
    crate::poll_identity_e2e::deploy(&case.stores).await;
    let Some((service, authorization)) =
        crate::service_scope_e2e::judged(name, &case.stores, &mut case.cdr).await
    else {
        return;
    };
    case.adapter = service.into_cdr();
    let correlation_id = dispatched(&case).await;
    let key = ml_dsa("pq-1");
    let (url, _keys) = serve(&case, &key).await;
    let entry: LocatableRef = serde_json::from_value(json!({
        "_type": "LOCATABLE_REF", "namespace": "local", "type": "COMPOSITION",
        "id": {"_type": "OBJECT_VERSION_ID", "value": written.as_str()}
    }))
    .unwrap();
    let mut finished = notification(&correlation_id.to_string(), CallbackOutcome::Completed);
    finished.entries = Some(vec![entry.clone()]);
    let mut finished = body(finished);
    finished.output = Some(case.flat.clone());
    assert_eq!(
        StatusCode::NO_CONTENT,
        post(&url, &key, Some(LAB), &finished).await
    );
    let (_, task, _) = case.task("order").await;
    assert_eq!(TaskState::Completed, task.state);
    assert_eq!(Some(vec![entry]), task.reported_entries);
    assert_eq!("closed", dispatch_state(&case, correlation_id).await);
    assert_eq!(
        vec![
            format!("system/template-{TEMPLATE_ID}.r"),
            format!("system/composition-{TEMPLATE_ID}.r"),
        ],
        crate::service_scope_e2e::asked(&authorization).await,
        "the template of the output, then the entry"
    );
}
