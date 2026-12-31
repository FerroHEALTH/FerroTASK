// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The scheduler of `serve` firing timers with their production effect
//! (`docs/architecture.md` sections 8.3 and 25.4): the statements a firing
//! runs stay flat in the size of the batch, the subject keys of a batch
//! open in one statement, a tick that stops at its limit says so and the
//! next drains the rest, `run` fires a backlog of more than one tick, and
//! no CDR call runs while a claim's transaction is open, in an individual
//! execution and in a group execution whose reached task is sealed under
//! its patient's key. At the reference CDR with authentication on, a timer
//! reaches a patient's task under the scope its lane asks for. Each case
//! says it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the definitions are built as canonical JSON, the wire seam of the generated model"
)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::routing::{get, post};
use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::adapter::{Config, client_tls};
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_server::scheduler::{FIRINGS_PER_TICK, Scheduler, Service};
use ferrotask_server::settings::migrate;
use ferrotask_store::executor;
use ferrotask_store::store::Store;
use ferrotask_store::subject::{self, Keyring};
use ferrotask_store::timer::ClaimInstant;
use ferrotask_store::transition::Recording;
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::containers::{CdrOptions, cdr_with};
use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};
use tokio::sync::watch;
use uuid::Uuid;

use crate::deploy_e2e::run_sql;
use crate::executing::{kek, lookup};
use crate::settings_e2e::{Stores, admitted, stores};

/// FerroTASK's service identity.
const SERVICE: &str = "ferrotask-service";

/// The instant every execution of a fleet is activated at.
const ACTIVATED: &str = "2026-12-11T09:00:00Z";

/// The subject every group plan's `patient` names.
const PATIENT: &str = "synthetic-subject-1";

fn task(id: &str) -> Value {
    json!({
        "_type": "PERFORMABLE_TASK", "id": id, "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": id}, "required": true
    })
}

/// A task `id` whose timeout abandons it a minute after it is reached.
fn timed(id: &str) -> Value {
    let mut item = task(id);
    item["timeout"] = json!({
        "_type": "TIMEOUT_SPEC",
        "after": {"_type": "Iso8601_duration", "value": "PT1M"},
        "outcome": "abandon"
    });
    item
}

/// A work plan of `subject_kind` whose body is the sequential group of
/// `members`.
fn plan(subject_kind: &str, members: &[Value]) -> Value {
    json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.timed_round.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Timed round"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "subject_kind": subject_kind,
        "plans": [{
            "_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "sequential", "join": "all",
                "members": members
            }
        }]
    })
}

/// One execution's plan: a task that times out a minute after activation.
fn individual() -> WorkPlan {
    serde_json::from_value(plan("individual", &[timed("t1")])).unwrap()
}

/// A plan of `subject_kind` whose first, optional task times out, which
/// reaches its second, focused on the mandatory `patient`, so the timeout's
/// reach asks the CDR for the patient's EHR (PROC 2.0.0 draft, "Group
/// subjects").
fn focused(subject_kind: &str) -> WorkPlan {
    let mut second = task("t2");
    second["focus"] =
        json!({"_type": "CONTEXT_EXPRESSION", "expression": "patient", "type": "PARTY_REF"});
    let mut first = timed("t1");
    first["required"] = json!(false);
    let mut definition = plan(subject_kind, &[first, second]);
    definition["context"] = json!([{
        "_type": "PARAMETER_VARIABLE", "name": "patient", "type": "PARTY_REF",
        "patient_derived": false, "is_mandatory": true
    }]);
    serde_json::from_value(definition).unwrap()
}

/// Registers `plan` as an approved artefact and returns its content hash in
/// hexadecimal.
async fn approved(stores: &Stores, plan: &WorkPlan) -> String {
    let canonical = hex::encode(serde_json::to_vec(plan).unwrap());
    run_sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256(decode('{canonical}', 'hex')), 'tp', 'timed', '1.0.0', decode('{canonical}', 'hex'), ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')) \
             ON CONFLICT DO NOTHING; \
             INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             SELECT sha256(decode('{canonical}', 'hex')), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[] \
             WHERE NOT EXISTS (SELECT FROM approval WHERE artefact_hash = sha256(decode('{canonical}', 'hex')))"
        ),
    )
    .await;
    let hash: Vec<u8> = sqlx::query_scalar("SELECT sha256($1)")
        .bind(serde_json::to_vec(plan).unwrap())
        .fetch_one(stores.owner.pool())
        .await
        .unwrap();
    hex::encode(hash)
}

/// Creates and activates `count` executions of `plan` at `activated`, each
/// for an EHR of its own sealed under that EHR's key, with `parameters`.
async fn fleet(
    stores: &Stores,
    plan: &WorkPlan,
    count: usize,
    activated: &str,
    parameters: &[Supplied],
) -> Vec<Uuid> {
    let hash = approved(stores, plan).await;
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let at = Iso8601DateTime {
        value: activated.to_owned(),
    };
    let person = PartyProxy::PartySelf(PartySelf { external_ref: None });
    let ring = keyring(stores);
    let mut ids = Vec::with_capacity(count);
    for _ in 0..count {
        let id = Uuid::now_v7();
        let ehr = Uuid::now_v7().to_string();
        let key = subject::key_for(stores.application.pool(), &ehr, &lookup(), &kek())
            .await
            .unwrap();
        // NOTE: docs/architecture.md section 8.5: a group execution has no key of its own; each patient's records are sealed under theirs.
        let individual = plan.subject_kind != Some(SubjectKind::Group);
        let recording = Recording {
            subject: individual.then_some(&key),
            service: Some(SERVICE),
            keyring: (!individual).then_some(&ring),
        };
        executor::create(
            stores.application.pool(),
            &Create {
                definition: plan,
                content_hash: &hash,
                loaded: Loaded::Usable,
                manifest: None,
                modules: None,
                subject_kind: plan
                    .subject_kind
                    .as_ref()
                    .unwrap_or(&SubjectKind::Individual),
                subject: &person,
                ehr_id: individual.then(|| HierObjectId::new(&ehr).unwrap()),
                time_zone: "Europe/Amsterdam",
                encounter: None,
                based_on: None,
                part_of: None,
                parameters,
                uid: id.into(),
                history_head: Uuid::nil().into(),
                act: Act {
                    caller: &caller,
                    at: &at,
                    reason: None,
                },
            },
            &crate::support::deployed(stores.application.pool(), &hash).await,
            recording,
        )
        .await
        .unwrap();
        executor::activate(
            stores.application.pool(),
            &FixtureCdr::default(),
            id,
            None,
            plan,
            Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
            recording,
        )
        .await
        .unwrap();
        ids.push(id);
    }
    ids
}

/// The keyring `serve` opens and makes subject keys with.
fn keyring(stores: &Stores) -> Keyring {
    Keyring::new(
        stores.application.pool().clone(),
        Arc::new(kek()),
        Arc::new(lookup()),
    )
}

/// A replica's scheduler as `serve` builds it, applying through the store
/// as the service identity over the CDR at `cdr`, whose token endpoint is
/// `token`.
fn replica(stores: &Stores, cdr: &str, token: &str) -> Scheduler {
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap());
    let base = url::Url::parse(&format!("{cdr}/openehr/v1")).unwrap();
    let service = ServiceCdr::new(
        &config,
        move || Some(base.clone()),
        ServiceToken::new(ClientCredentials::new(
            Endpoint::Token(url::Url::parse(&format!("{token}/token")).unwrap()),
            SERVICE.to_owned(),
            "stub".to_owned().into(),
        ))
        .unwrap(),
    )
    .unwrap();
    applying(stores, service)
}

/// A replica's scheduler as `serve` builds it, acting through `service`.
fn applying(stores: &Stores, service: ServiceCdr) -> Scheduler {
    Scheduler::applying(
        stores.application.clone(),
        stores.lane(&stores.application),
        Some(keyring(stores)),
        Some(Service::new(
            SERVICE.to_owned(),
            service,
            &crate::access::recorder(&crate::access::memory().0),
        )),
    )
}

async fn seeded() -> Stores {
    let stores = stores().await;
    migrate::run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    stores
}

/// The statements the application role ran since the last reset, with
/// their calls.
async fn statements(stores: &Stores) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT query, calls FROM pg_stat_statements \
         WHERE userid = (SELECT oid FROM pg_roles WHERE rolname = 'task_app') ORDER BY calls DESC",
    )
    .fetch_all(stores.owner.pool())
    .await
    .unwrap()
}

async fn reset(stores: &Stores) {
    sqlx::query("SELECT pg_stat_statements_reset()")
        .execute(stores.owner.pool())
        .await
        .unwrap();
}

/// Fires the fleet due at `due` in one tick and returns the statements per
/// firing and the calls of the batch key read.
async fn counted(
    stores: &Stores,
    scheduler: &Scheduler,
    due: Timestamp,
    fleet: usize,
) -> (f64, i64, usize) {
    let (_stop, running) = watch::channel(false);
    reset(stores).await;
    let tick = scheduler.tick(ClaimInstant::At(due), &running).await;
    assert!(tick.stopped.is_none(), "{:?}", tick.stopped);
    assert_eq!(fleet, tick.fired.len());
    let counted = statements(stores).await;
    let total: i64 = counted.iter().map(|(_, calls)| calls).sum();
    let keys = counted
        .iter()
        .filter(|(query, _)| query.contains("LEFT JOIN subject_key"))
        .map(|(_, calls)| calls)
        .sum();
    assert!(
        counted
            .iter()
            .all(|(query, _)| !query.contains("SELECT key_id FROM work_plan_execution")),
        "no firing reads its execution's key on its own"
    );
    let per = f64::from(u32::try_from(total).unwrap()) / f64::from(u32::try_from(fleet).unwrap());
    (per, keys, tick.batches)
}

#[tokio::test]
async fn a_firing_s_statements_stay_flat_and_a_batch_opens_its_keys_once() {
    if !admitted("a_firing_s_statements_stay_flat_and_a_batch_opens_its_keys_once") {
        return;
    }
    let stores = seeded().await;
    run_sql(
        &stores.owner,
        "CREATE EXTENSION IF NOT EXISTS pg_stat_statements".to_owned(),
    )
    .await;
    let plan = individual();
    fleet(&stores, &plan, 8, ACTIVATED, &[]).await;
    fleet(&stores, &plan, 64, "2026-12-11T10:00:00Z", &[]).await;
    let scheduler = replica(&stores, "http://127.0.0.1:9", "http://127.0.0.1:9");
    let (few, few_keys, few_batches) = counted(
        &stores,
        &scheduler,
        "2026-12-11T09:01:00Z".parse().unwrap(),
        8,
    )
    .await;
    let (many, many_keys, many_batches) = counted(
        &stores,
        &scheduler,
        "2026-12-11T10:01:00Z".parse().unwrap(),
        64,
    )
    .await;
    println!("statements per firing: {few:.1} at 8 timers, {many:.1} at 64 timers");
    // NOTE: no specification governs this: our own design; up to four batches run side by side and each opens the keys of its own timers once.
    assert_eq!(
        i64::try_from(few_batches).unwrap(),
        few_keys,
        "one key read per batch for 8 timers"
    );
    assert_eq!(
        i64::try_from(many_batches).unwrap(),
        many_keys,
        "one key read per batch for 64 timers"
    );
    assert!(
        many <= few * 1.1,
        "the statements of a firing do not grow with the batch: {few:.1} at 8, {many:.1} at 64"
    );
}

/// The `fired_at` count of the timers of `executions`.
async fn fired(stores: &Stores, executions: &[Uuid]) -> i64 {
    sqlx::query_scalar("SELECT count(fired_at) FROM timer WHERE execution_id = ANY($1)")
        .bind(executions)
        .fetch_one(stores.owner.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_tick_that_stops_at_its_limit_says_so_and_run_drains_the_backlog() {
    if !admitted("a_tick_that_stops_at_its_limit_says_so_and_run_drains_the_backlog") {
        return;
    }
    let stores = seeded().await;
    let plan = individual();
    let backlog = FIRINGS_PER_TICK + 16;
    let ids = fleet(&stores, &plan, backlog, ACTIVATED, &[]).await;
    let scheduler = replica(&stores, "http://127.0.0.1:9", "http://127.0.0.1:9");
    let (_stop, running) = watch::channel(false);
    let due = ClaimInstant::At("2026-12-11T09:01:00Z".parse().unwrap());
    let first = scheduler.tick(due, &running).await;
    assert!(first.stopped.is_none(), "{:?}", first.stopped);
    assert_eq!(FIRINGS_PER_TICK, first.fired.len());
    assert!(!first.drained, "a tick at its limit has not drained");
    let second = scheduler.tick(due, &running).await;
    assert_eq!(16, second.fired.len());
    assert!(second.drained, "the next tick drains the rest");
    assert_eq!(i64::try_from(backlog).unwrap(), fired(&stores, &ids).await);

    let late = fleet(&stores, &plan, backlog, "2020-01-01T00:00:00Z", &[]).await;
    let (stop, stopping) = watch::channel(false);
    let looping = tokio::spawn(scheduler.run(
        crate::support::read_settings(&stores.application).await,
        stopping,
    ));
    tokio::time::timeout(Duration::from_secs(120), async {
        while fired(&stores, &late).await < i64::try_from(backlog).unwrap() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("run fires a backlog of more than one tick");
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(30), looping)
        .await
        .expect("the stopped loop returns")
        .unwrap();
}

/// What the stub CDR saw: for each call, how many of the application
/// role's sessions had a transaction open when it arrived.
#[derive(Clone)]
struct Seen {
    owner: Store,
    open: Arc<Mutex<Vec<i64>>>,
}

async fn token() -> Json<Value> {
    Json(json!({"access_token": "unchecked", "token_type": "Bearer", "expires_in": 600}))
}

async fn ehr(State(seen): State<Seen>) -> http::StatusCode {
    let open: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity \
         WHERE datname = current_database() AND usename = 'task_app' \
         AND xact_start IS NOT NULL AND pid <> pg_backend_pid()",
    )
    .fetch_one(seen.owner.pool())
    .await
    .unwrap();
    seen.open.lock().unwrap().push(open);
    // NOTE: no specification governs this: our own design; the answer is held long enough that an open transaction would be seen.
    tokio::time::sleep(Duration::from_millis(300)).await;
    // NOTE: docs/architecture.md section 9.1: a 404 is no EHR for the subject, so the focused task fails with its reason.
    http::StatusCode::NOT_FOUND
}

/// The parameter `patient` of a [`focused`] plan: the person `id` in
/// `namespace`.
fn patient(namespace: &str, id: &str) -> Vec<Supplied> {
    vec![Supplied {
        name: "patient".to_owned(),
        r#type: "PARTY_REF".to_owned(),
        value: json!({
            "_type": "PARTY_REF",
            "namespace": namespace,
            "type": "PERSON",
            "id": {"_type": "GENERIC_ID", "value": id, "scheme": "local"}
        }),
    }]
}

/// Fires the timeouts of four executions of [`focused`] of `subject_kind`,
/// whose reach asks the stub CDR for the patient's EHR, and asserts that no
/// transaction of the application role was open during a CDR call and that
/// the reached task is sealed under a patient's key.
async fn reach_outside_claims(subject_kind: &str) {
    let stores = seeded().await;
    let plan = focused(subject_kind);
    let parameters = patient("ferrotask.test", PATIENT);
    let ids = fleet(&stores, &plan, 4, ACTIVATED, &parameters).await;
    let seen = Seen {
        owner: stores.owner.clone(),
        open: Arc::new(Mutex::new(Vec::new())),
    };
    let app = axum::Router::new()
        .route("/token", post(token))
        .route("/openehr/v1/ehr", get(ehr))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let scheduler = replica(&stores, &base, &base);
    let (_stop, running) = watch::channel(false);
    let tick = scheduler
        .tick(
            ClaimInstant::At("2026-12-11T09:01:00Z".parse().unwrap()),
            &running,
        )
        .await;
    server.abort();
    assert!(tick.stopped.is_none(), "{subject_kind}: {:?}", tick.stopped);
    assert_eq!(4, tick.fired.len(), "{subject_kind}: every timeout fired");
    let open = seen.open.lock().unwrap().clone();
    assert!(!open.is_empty(), "{subject_kind}: the reach asked the CDR");
    assert!(
        open.iter().all(|count| *count == 0),
        "{subject_kind}: no transaction of the application role was open during a CDR call: {open:?}"
    );
    assert_eq!(4, fired(&stores, &ids).await);
    let sealed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM item_execution \
         WHERE execution_id = ANY($1) AND item_id = 't2' AND key_id IS NOT NULL",
    )
    .bind(&ids)
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        4, sealed,
        "{subject_kind}: each reached task is sealed under its patient's key"
    );
}

#[tokio::test]
async fn no_cdr_call_runs_while_a_claim_s_transaction_is_open() {
    if !admitted("no_cdr_call_runs_while_a_claim_s_transaction_is_open") {
        return;
    }
    Box::pin(reach_outside_claims("individual")).await;
}

#[tokio::test]
async fn no_cdr_call_runs_while_a_group_execution_s_claim_is_open() {
    if !admitted("no_cdr_call_runs_while_a_group_execution_s_claim_is_open") {
        return;
    }
    Box::pin(reach_outside_claims("group")).await;
}

#[tokio::test]
async fn a_timer_reaches_a_patient_s_task_at_a_cdr_that_judges_scopes() {
    const CASE: &str = "a_timer_reaches_a_patient_s_task_at_a_cdr_that_judges_scopes";
    if !admitted(CASE) {
        return;
    }
    let mut cdr = cdr_with(CdrOptions::default()).await.unwrap();
    let person = crate::reference_cdr_e2e::seeded(&cdr, 1, 0)
        .await
        .ehrs
        .remove(0);
    let stores = seeded().await;
    let parameters = patient(person.subject.namespace(), person.subject.id());
    let ids = fleet(&stores, &focused("group"), 1, ACTIVATED, &parameters).await;
    let Some((service, authorization)) =
        crate::service_scope_e2e::judged(CASE, &stores, &mut cdr).await
    else {
        return;
    };
    let (_stop, running) = watch::channel(false);
    let tick = applying(&stores, service)
        .tick(
            ClaimInstant::At("2026-12-11T09:01:00Z".parse().unwrap()),
            &running,
        )
        .await;
    assert!(tick.stopped.is_none(), "{:?}", tick.stopped);
    assert_eq!(1, tick.fired.len(), "the timeout fired");
    let key = subject::key_for(
        stores.application.pool(),
        person.ehr_id.as_str(),
        &lookup(),
        &kek(),
    )
    .await
    .unwrap();
    let reached: (String, Option<Uuid>) = sqlx::query_as(
        "SELECT state, key_id FROM item_execution WHERE execution_id = $1 AND item_id = 't2'",
    )
    .bind(ids[0])
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        ("available".to_owned(), Some(key.key_id())),
        reached,
        "the task the timeout reached is available, under the key of the EHR the CDR named"
    );
    assert_eq!(
        vec!["system/composition-*.r"],
        crate::service_scope_e2e::asked(&authorization).await
    );
}
