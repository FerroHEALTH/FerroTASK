// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A hold's expiry in the scheduler of `serve` (PROC 2.0.0 draft, `HOLD`;
//! `docs/architecture.md` sections 7.5, 25.1 and 25.10): the loop `serve`
//! runs ends an open hold whose `hold_until` has passed with its
//! `hold_expired` event and applies its outcome to the held task, holds it
//! while the global halt, its artefact's halt or safe mode holds, and two
//! replicas end it once. Each case says it skipped and returns at once
//! without `FERROTASK_E2E=1`.

#![expect(clippy::disallowed_types, reason = "history bodies are read as JSON")]

use std::sync::Arc;
use std::time::Duration;

use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::adapter::{Config, client_tls};
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_engine::execution::{Act, Caller, Source};
use ferrotask_engine::history::Pending;
use ferrotask_engine::perform::Rights;
use ferrotask_server::scheduler::{Scheduler, Service};
use ferrotask_server::settings::migrate::run as seed_settings;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::execution;
use ferrotask_store::executor::{self, Transitioning};
use ferrotask_store::history;
use ferrotask_store::moves;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::subject;
use ferrotask_store::subject::Keyring;
use ferrotask_store::timer::ClaimInstant;
use ferrotask_store::transition::Recording;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::structure_event::StructureEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::Value;
use tokio::sync::watch;
use wiremock::MockServer;
use wiremock::matchers::any;
use wiremock::{Mock, ResponseTemplate};

use crate::deploy_e2e::run as sql;
use crate::priority_e2e::{EXECUTION, executing, kek, lookup, work_plan};
use crate::settings_e2e::{Stores, admitted, stores};

/// The subject's EHR.
const EHR: &str = "7a2c0e51-3b4d-4f6a-8c9e-1d2f3a4b5c62";

/// The hold.
const HOLD: &str = "6e1d2c3b-4a59-4f8e-9d7c-0b1a2c3d4e5f";

/// FerroTASK's service identity.
const SERVICE: &str = "ferrotask-service";

fn recording(key: &SubjectKey) -> Recording<'_> {
    Recording {
        data_category: "default",
        subject: Some(key),
        service: Some(SERVICE),
        keyring: None,
    }
}

fn instant(value: &str) -> Iso8601DateTime {
    Iso8601DateTime {
        value: value.to_owned(),
    }
}

fn person() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    }
}

/// The store with [`EXECUTION`] running, its task `t1` underway and held
/// by an exit's hold that ends by itself at `until`, and the subject's
/// key.
async fn held(until: &str) -> (Stores, SubjectKey) {
    let stores = stores().await;
    seed_settings(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let key = subject::key_for(stores.application.pool(), EHR, &lookup(), &kek())
        .await
        .unwrap();
    executing(&stores, EHR, &key).await;
    let task = item(&stores, &key, "t1").await;
    let (caller, at) = (person(), instant("2026-12-11T09:40:00Z"));
    let plan = work_plan();
    executor::transition(
        stores.application.pool(),
        &FixtureCdr::default(),
        Transitioning {
            task: execution::uuid(&task.0.uid).unwrap(),
            expected: task.1,
            verb: &TaskTransition::Commence,
            definition: &plan,
            task_definitions: &[],
            entries: Vec::new(),
            rights: Rights::default(),
            comment: None,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        recording(&key),
    )
    .await
    .unwrap();
    let hold = ferrotask_engine::moves::hold::record(
        ferrotask_engine::moves::hold::Subject {
            uid: HierObjectId::new(HOLD).unwrap(),
            work_plan_execution: HierObjectId::new(EXECUTION.to_string()).unwrap(),
            task_execution: task.0.uid.clone(),
        },
        HoldCause::Exit,
        TaskTransition::Cancel,
        Some(instant(until)),
        instant("2026-12-11T09:50:00Z"),
    );
    let opened = StructureEvent {
        sequence: 0,
        time: instant("2026-12-11T09:50:00Z"),
        source: EventSource::System,
        actor: None,
        reason: None,
        comment: None,
        kind: StructureEventKind::HoldOpened,
        item_execution: Some(task.0.uid.clone()),
        item_id: None,
        record: Some(hold.uid.clone()),
        code: None,
        instant: None,
    };
    let mut tx = stores.application.pool().begin().await.unwrap();
    moves::open_hold(
        &mut tx,
        EXECUTION,
        &hold,
        recording(&key),
        vec![Pending::new(ExecutionEvent::from(opened)).unwrap()],
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (stores, key)
}

/// The task execution of `item_id` and its row version.
async fn item(
    stores: &Stores,
    key: &SubjectKey,
    item_id: &str,
) -> (
    openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution,
    i64,
) {
    let mut conn = stores.application.pool().acquire().await.unwrap();
    execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) if task.item_id == item_id => {
                Some((*task, stored.row_version))
            }
            _ => None,
        })
        .unwrap()
}

async fn hold_state(stores: &Stores) -> String {
    sqlx::query_scalar("SELECT hold_state FROM hold WHERE hold_id = $1")
        .bind(HOLD)
        .fetch_one(stores.owner.pool())
        .await
        .unwrap()
}

/// The `STRUCTURE_EVENT` kinds and sources of [`EXECUTION`]'s history.
async fn structure_events(stores: &Stores, key: &SubjectKey) -> Vec<(String, String)> {
    history::rows(stores.application.pool(), EXECUTION)
        .await
        .unwrap()
        .into_iter()
        .filter(|row| row.event_kind == "STRUCTURE_EVENT")
        .map(|row| {
            let body = match &row.seal_algorithm {
                Some(algorithm) => key
                    .open(history::BODY_COLUMN, algorithm, &row.body)
                    .unwrap()
                    .to_vec(),
                None => row.body.clone(),
            };
            let event: Value = serde_json::from_slice(&body).unwrap();
            let text = |name: &str| event[name].as_str().unwrap_or("-").to_owned();
            (text("kind"), text("source"))
        })
        .collect()
}

/// A replica's scheduler as `serve` builds it, applying through the store
/// as the service identity over the CDR `cdr`, with the token endpoint it
/// reads its token from.
async fn replica(stores: &Stores, cdr: &MockServer) -> (Scheduler, MockServer) {
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap());
    let token = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "unchecked", "token_type": "Bearer", "expires_in": 600
        })))
        .mount(&token)
        .await;
    let url = url::Url::parse(&cdr.uri()).unwrap();
    let service_cdr = ServiceCdr::new(
        &config,
        move || Some(url.clone()),
        ServiceToken::new(ClientCredentials::new(
            Endpoint::Token(url::Url::parse(&format!("{}/token", token.uri())).unwrap()),
            SERVICE.to_owned(),
            "stub".to_owned().into(),
        ))
        .unwrap(),
    )
    .unwrap();
    let scheduler = Scheduler::applying(
        stores.application.clone(),
        SettingsCache::new(stores.application.clone()),
        stores.lane(&stores.application),
        Some(Keyring::opening(
            stores.application.pool().clone(),
            Arc::new(kek()),
        )),
        Some(Service::new(
            SERVICE.to_owned(),
            service_cdr,
            &crate::access::recorder(&crate::access::memory().0),
        )),
    );
    (scheduler, token)
}

async fn nowhere() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn serve_s_scheduler_ends_an_expired_hold_and_applies_its_outcome() {
    if !admitted("serve_s_scheduler_ends_an_expired_hold_and_applies_its_outcome") {
        return;
    }
    let (stores, key) = held("2026-12-11T10:00:00Z").await;
    let cdr = nowhere().await;
    let (scheduler, _token) = replica(&stores, &cdr).await;
    let (stop, stopping) = watch::channel(false);
    let running = tokio::spawn(scheduler.run(stopping));
    tokio::time::timeout(Duration::from_secs(60), async {
        while hold_state(&stores).await == "open" {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("serve's loop ends the hold within a minute");
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(30), running)
        .await
        .expect("the stopped loop returns")
        .unwrap();
    assert_eq!("expired", hold_state(&stores).await);
    assert_eq!(
        "cancelled",
        item(&stores, &key, "t1").await.0.state.as_str(),
        "the hold's outcome is applied to the held task"
    );
    assert_eq!(
        vec![
            ("hold_opened".to_owned(), "system".to_owned()),
            ("hold_expired".to_owned(), "timer".to_owned()),
        ],
        structure_events(&stores, &key).await,
        "the expiry is recorded with its event, the timer as its source"
    );
    history::verify(stores.application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_hold_not_yet_due_stays_open() {
    if !admitted("a_hold_not_yet_due_stays_open") {
        return;
    }
    let (stores, _key) = held("2027-01-04T12:05:00Z").await;
    let cdr = nowhere().await;
    let (scheduler, _token) = replica(&stores, &cdr).await;
    let (_stop, running) = watch::channel(false);
    let early = "2027-01-04T12:04:59Z".parse().unwrap();
    let tick = scheduler.tick(ClaimInstant::At(early), &running).await;
    assert!(tick.expiry_stopped.is_none(), "{:?}", tick.expiry_stopped);
    assert_eq!(Vec::<String>::new(), tick.expired);
    assert_eq!("open", hold_state(&stores).await);
    let due = "2027-01-04T12:05:00Z".parse().unwrap();
    let tick = scheduler.tick(ClaimInstant::At(due), &running).await;
    assert!(tick.expiry_stopped.is_none(), "{:?}", tick.expiry_stopped);
    assert_eq!(vec![HOLD.to_owned()], tick.expired);
    assert_eq!("expired", hold_state(&stores).await);
}

/// Asserts that a tick under what `holding` sets ends no hold, and one
/// after `releasing`, if given, ends it.
async fn held_while(holding: String, releasing: Option<String>) {
    let (stores, _key) = held("2026-12-11T10:00:00Z").await;
    let cdr = nowhere().await;
    let (scheduler, _token) = replica(&stores, &cdr).await;
    let (_stop, running) = watch::channel(false);
    sql(&stores.owner, holding).await;
    let tick = scheduler.tick(ClaimInstant::Database, &running).await;
    assert!(tick.expiry_stopped.is_none(), "{:?}", tick.expiry_stopped);
    assert_eq!(Vec::<String>::new(), tick.expired, "the hold is held");
    assert_eq!("open", hold_state(&stores).await);
    let Some(releasing) = releasing else {
        return;
    };
    sql(&stores.owner, releasing).await;
    let tick = scheduler.tick(ClaimInstant::Database, &running).await;
    assert!(tick.expiry_stopped.is_none(), "{:?}", tick.expiry_stopped);
    assert_eq!(vec![HOLD.to_owned()], tick.expired, "released, it expires");
}

#[tokio::test]
async fn no_hold_expires_under_the_global_halt() {
    if !admitted("no_hold_expires_under_the_global_halt") {
        return;
    }
    Box::pin(held_while(
        "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
         VALUES ('global', NULL, true, 'approver', 'recall', decode(repeat('b1', 32), 'hex'))"
            .to_owned(),
        Some(
            "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
             VALUES ('global', NULL, false, 'approver', 'released', decode(repeat('b2', 32), 'hex'))"
                .to_owned(),
        ),
    ))
    .await;
}

#[tokio::test]
async fn no_hold_expires_under_its_artefact_s_halt() {
    if !admitted("no_hold_expires_under_its_artefact_s_halt") {
        return;
    }
    Box::pin(held_while(
        "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
         SELECT 'artefact', artefact_hash, true, 'approver', 'recall', decode(repeat('b1', 32), 'hex') \
         FROM work_plan_execution"
            .to_owned(),
        Some(
            "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
             SELECT 'artefact', artefact_hash, false, 'approver', 'released', decode(repeat('b2', 32), 'hex') \
             FROM work_plan_execution"
                .to_owned(),
        ),
    ))
    .await;
}

#[tokio::test]
async fn no_hold_expires_in_safe_mode() {
    if !admitted("no_hold_expires_in_safe_mode") {
        return;
    }
    Box::pin(held_while(
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq, \
         entered_by) VALUES ('entered', 1, decode(repeat('a1', 32), 'hex'), 0, 0, 'replica')"
            .to_owned(),
        None,
    ))
    .await;
}

#[tokio::test]
async fn two_replicas_end_a_hold_once() {
    if !admitted("two_replicas_end_a_hold_once") {
        return;
    }
    let (stores, key) = held("2026-12-11T10:00:00Z").await;
    let cdr = nowhere().await;
    let (one, _one) = replica(&stores, &cdr).await;
    let (other, _other) = replica(&stores, &cdr).await;
    let (_stop, running) = watch::channel(false);
    let (a, b) = tokio::join!(
        one.tick(ClaimInstant::Database, &running),
        other.tick(ClaimInstant::Database, &running)
    );
    assert!(a.expiry_stopped.is_none(), "{:?}", a.expiry_stopped);
    assert!(b.expiry_stopped.is_none(), "{:?}", b.expiry_stopped);
    assert_eq!(
        vec![HOLD.to_owned()],
        a.expired.into_iter().chain(b.expired).collect::<Vec<_>>(),
        "one replica ends the hold"
    );
    let expired = structure_events(&stores, &key)
        .await
        .into_iter()
        .filter(|(kind, _)| kind == "hold_expired")
        .count();
    assert_eq!(1, expired, "once");
}
