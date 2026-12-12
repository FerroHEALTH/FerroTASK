// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The REST API over the store and the reference CDR (`docs/architecture.md`
//! section 11.1): a work plan loaded, approved, deployed, an execution
//! created for a seeded EHR and activated, read, its first task read and
//! moved with `If-Match`, and its history read, each over HTTP. A stale
//! and a missing `If-Match` are refused, other content under a loaded
//! identifier is refused, and a caller who reads no EHR of the execution
//! sees none of it. The execution operations run on executions created for
//! several subjects at once: an update, a suspension and its resumption, a
//! notification, a marking in error by a caller with the right to correct
//! records, a replacement, a cancellation and an abandonment. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the API's bodies are read and written as JSON, the wire seam"
)]

use std::sync::Arc;

use axum::Router;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_server::api::{Admission, Admit, Api, BASE, Keys, Principal, routes};
use ferrotask_server::audit::AccessLog;
use ferrotask_server::audit::cdr::Recorder;
use ferrotask_server::scheduler::Service;
use ferrotask_server::settings::migrate::run as seed_settings;
use ferrotask_server::settings::rights::{Person, Role};
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_testkit::containers::{Cdr, cdr};
use ferrotask_testkit::seed::{Plan, Seeder, TEMPLATE_ID};
use http::request::Parts;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use reqwest::StatusCode;
use serde_json::{Value, json};
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::commit_e2e::adapter;

/// A CDR port at `url` as [`adapter`] makes one.
fn adapter_at(url: &str) -> ItsRestCdr {
    use ferrotask_cdr::adapter::{Config, client_tls};
    use openehr_its::rest::client::{Credentials, RetryPolicy};
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(std::time::Duration::from_secs(30))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: std::time::Duration::from_millis(1),
            max_backoff: std::time::Duration::from_millis(1),
        });
    let url = url::Url::parse(url).unwrap();
    ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        Credentials::bearer("unchecked"),
    )
    .unwrap()
}
use crate::deploy_e2e::run as sql;
use crate::settings_e2e::{Stores, admitted, deviates_on_ehrbase, stores};

/// The person every request of a case is made for.
const NURSE: &str = "nurse";

/// The person with the right to correct records.
const CORRECTOR: &str = "corrector";

/// The one caller every request of a case is made for.
struct Fixed(Principal);

impl Admit for Fixed {
    fn principal<'a>(&'a self, _parts: &'a mut Parts) -> Admission<'a> {
        let principal = self.0.clone();
        Box::pin(async move { Ok(principal) })
    }
}

/// A work plan whose one plan's body is a sequential group of `record`, a
/// performable task that commits through the CDR's template, and `review`.
fn work_plan(version: &str, name: &str) -> Value {
    let task = |id: &str, node: &str| {
        json!({
            "_type": "PERFORMABLE_TASK",
            "id": id,
            "archetype_node_id": node,
            "name": {"_type": "DV_TEXT", "value": id},
            "required": true
        })
    };
    let mut record = task("record", "id9");
    record["action"] = json!({
        "_type": "ENTRY_ACTION",
        "template_id": {"_type": "TEMPLATE_ID", "value": TEMPLATE_ID}
    });
    json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": format!("org.example.hospital::openEHR-PROC-WORK_PLAN.api_note.v{version}")
        },
        "name": {"_type": "DV_TEXT", "value": name},
        "archetype_node_id": "id1",
        "original_language": {
            "_type": "Terminology_code",
            "terminology_id": "ISO_639-1",
            "code_string": "en"
        },
        "description": {
            "_type": "RESOURCE_DESCRIPTION",
            "original_author": {"name": "author"},
            "lifecycle_state": "published"
        },
        "subject_kind": "individual",
        "plans": [{
            "_type": "TASK_PLAN",
            "id": "p1",
            "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP",
                "id": "body",
                "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"},
                "required": true,
                "ordering": "sequential",
                "join": "all",
                "members": [record, task("review", "id10")]
            }
        }]
    })
}

struct Case {
    stores: Stores,
    client: reqwest::Client,
    base: String,
    subject_id: String,
    namespace: String,
    outsider: String,
    corrector: String,
    servers: Vec<tokio::task::JoinHandle<()>>,
    records: Arc<crate::access::Memory>,
    _nowhere: MockServer,
    _token: MockServer,
    _cdr: Cdr,
}

impl Drop for Case {
    fn drop(&mut self) {
        for server in &self.servers {
            server.abort();
        }
    }
}

impl Case {
    /// The seeded subject as a `PARTY_SELF` naming the person.
    fn subject(&self) -> Value {
        json!({
            "_type": "PARTY_SELF",
            "external_ref": {
                "_type": "PARTY_REF",
                "namespace": self.namespace,
                "type": "PERSON",
                "id": {"_type": "GENERIC_ID", "value": self.subject_id, "scheme": "local"}
            }
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{BASE}{path}", self.base)
    }

    async fn post(&self, path: &str, body: &Value) -> (StatusCode, Value) {
        let response = self
            .client
            .post(self.url(path))
            .json(body)
            .send()
            .await
            .unwrap();
        answer(response).await
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        answer(self.client.get(self.url(path)).send().await.unwrap()).await
    }
}

async fn answer(response: reqwest::Response) -> (StatusCode, Value) {
    let status = response.status();
    let text = response.text().await.unwrap();
    let body = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap()
    };
    (status, body)
}

/// Serves the API for a caller whose CDR port is `cdr`, each call that
/// reaches patient data recorded in `log` in the caller's name.
async fn serve(
    stores: &Stores,
    service: Service,
    cdr: ItsRestCdr,
    log: &AccessLog,
    nurse: Person,
) -> (String, tokio::task::JoinHandle<()>) {
    let recorder = Recorder::new(
        log.clone(),
        ferrotask_server::audit::step::operator(&nurse, None),
        || Some(url::Url::parse(crate::access::ORIGIN).unwrap()),
    );
    let lane = stores.lane(&stores.application);
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    let api = Api::new(
        Arc::new(Fixed(Principal {
            person: nurse,
            actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
            roles: Vec::new(),
            cdr: recorder.wrap(cdr),
        })),
        stores.application.clone(),
        cache,
        lane,
        service,
        Keys {
            kek: Arc::new(Kek::new("kek-a", &[0x4b; 32]).unwrap()),
            lookup: Arc::new(
                LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap(),
            ),
        },
    );
    let app = Router::new().nest(BASE, routes().router(api));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, server)
}

async fn case() -> Case {
    let cdr = cdr().await.unwrap();
    let seed = Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs: 1,
            compositions_per_ehr: 0,
            concurrency: 1,
        })
        .await
        .unwrap();
    let (service, token) =
        crate::reference_cdr_auth_e2e::adapter(&cdr, "unchecked".to_owned()).await;
    let stores = stores().await;
    seed_settings(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let (log, records) = crate::access::memory();
    let service = Service::new(
        "ferrotask".to_owned(),
        service,
        &crate::access::recorder(&log),
    );
    let (base, server) = serve(
        &stores,
        service.clone(),
        adapter(&cdr),
        &log,
        Person::new(NURSE, []),
    )
    .await;
    let (corrector, third) = serve(
        &stores,
        service.clone(),
        adapter(&cdr),
        &log,
        Person::new(CORRECTOR, [Role::RecordCorrector]),
    )
    .await;
    let nowhere = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(404))
        .mount(&nowhere)
        .await;
    let (outsider, other) = serve(
        &stores,
        service,
        adapter_at(&nowhere.uri()),
        &log,
        Person::new(NURSE, []),
    )
    .await;
    let seeded = &seed.ehrs[0].subject;
    Case {
        stores,
        client: reqwest::Client::new(),
        base,
        subject_id: seeded.id().to_owned(),
        namespace: seeded.namespace().to_owned(),
        outsider,
        corrector,
        servers: vec![server, other, third],
        records,
        _nowhere: nowhere,
        _token: token,
        _cdr: cdr,
    }
}

/// Approves the artefact `hash` for the OPTs its upload stored, as the
/// `approval` table holds it: the store has no approval operation yet.
async fn approve(stores: &Stores, hash: &str) {
    sql(
        &stores.owner,
        format!(
            "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             SELECT decode('{hash}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), \
             ARRAY(SELECT content_hash FROM template)"
        ),
    )
    .await;
}

#[tokio::test]
async fn a_work_plan_runs_through_the_rest_api() {
    const CASE: &str = "a_work_plan_runs_through_the_rest_api";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(through_the_api())).await;
}

#[tokio::test]
async fn activation_evaluates_the_definitions_timeline_origin() {
    const CASE: &str = "activation_evaluates_the_definitions_timeline_origin";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(origin_through_the_api())).await;
}

async fn origin_through_the_api() {
    let case = Box::pin(case()).await;
    let mut plan = work_plan("1.0.0", "API note");
    plan["context"] = json!([{
        "_type": "PARAMETER_VARIABLE",
        "name": "surgery",
        "type": "Iso8601_date_time",
        "patient_derived": false,
        "is_mandatory": true
    }]);
    plan["timeline_origin"] = json!({
        "_type": "CONTEXT_EXPRESSION",
        "expression": "surgery",
        "type": "Iso8601_date_time"
    });
    let (status, loaded) = case.post("/artefacts", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &hash).await;
    let (status, deployed) = case
        .post("/deployments", &json!({"artefact": hash, "settings": {}}))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    let parameters = json!([{
        "name": "surgery",
        "type": "Iso8601_date_time",
        "value": "2027-01-05T08:00:00"
    }]);
    let (status, created) = case
        .post(
            "/executions",
            &json!({
                "definition": hash,
                "subject": case.subject(),
                "time_zone": "Europe/Amsterdam",
                "parameters": parameters
            }),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let (status, activated) = case
        .post(&format!("/executions/{execution}/$activate"), &json!({}))
        .await;
    assert_eq!(StatusCode::NO_CONTENT, status, "{activated}");
    let (status, read) = case.get(&format!("/executions/{execution}")).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!(
        "2027-01-05T08:00:00+01:00", read["work_plan"]["record"]["timeline_origin"]["value"],
        "the definition's origin in the execution's zone, not the activation time"
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each operation where it happens"
)]
async fn through_the_api() {
    let case = Box::pin(case()).await;

    let (status, refused) = case
        .post("/artefacts/$validate", &json!({"_type": "WORK_PLAN"}))
        .await;
    assert_eq!(StatusCode::OK, status);
    assert_ne!(
        Some(0),
        refused["refusals"].as_array().map(Vec::len),
        "{refused}"
    );

    let plan = work_plan("1.0.0", "API note");
    let (status, loaded) = case.post("/artefacts", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    assert_eq!("draft", loaded["approval_state"]);
    assert_eq!(json!(["author"]), loaded["authors"]);
    let (status, again) = case.post("/artefacts", &plan).await;
    assert_eq!(
        (StatusCode::OK, hash.as_str()),
        (status, again["content_hash"].as_str().unwrap())
    );
    let (status, taken) = case.post("/artefacts", &work_plan("1.0.0", "Other")).await;
    assert_eq!(StatusCode::CONFLICT, status);
    assert_eq!(
        "https://ferrotask.eu/problems/identifier-taken",
        taken["type"]
    );
    let (status, read) = case.get(&format!("/artefacts/{hash}")).await;
    assert_eq!(StatusCode::OK, status);
    assert_eq!("WORK_PLAN", read["definition"]["_type"]);

    let (status, unready) = case
        .post("/deployments", &json!({"artefact": hash, "settings": {}}))
        .await;
    assert_eq!(StatusCode::CONFLICT, status, "{unready}");
    approve(&case.stores, &hash).await;
    let (status, deployed) = case
        .post("/deployments", &json!({"artefact": hash, "settings": {}}))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    assert_eq!(1, deployed["version"]);

    let subject = case.subject();
    let (status, created) = case
        .post(
            "/executions",
            &json!({"definition": hash, "subjects": [subject], "time_zone": "Europe/Amsterdam"}),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["executions"][0].as_str().unwrap().to_owned();
    let (status, _) = case
        .post(&format!("/executions/{execution}/$activate"), &json!({}))
        .await;
    assert_eq!(StatusCode::NO_CONTENT, status);
    let (status, again) = case
        .post(&format!("/executions/{execution}/$activate"), &json!({}))
        .await;
    assert_eq!(StatusCode::CONFLICT, status, "{again}");

    let (status, read) = case.get(&format!("/executions/{execution}")).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!("active", read["work_plan"]["record"]["status"]);
    let record = read["item_executions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["record"]["item_id"] == "record")
        .unwrap()["record"]["uid"]["value"]
        .as_str()
        .unwrap()
        .to_owned();

    let task = case
        .client
        .get(case.url(&format!("/tasks/{record}")))
        .send()
        .await
        .unwrap();
    let etag = task
        .headers()
        .get("etag")
        .map(|tag| tag.to_str().unwrap().to_owned());
    let (status, task) = answer(task).await;
    assert_eq!(StatusCode::OK, status, "{task}");
    let etag = etag.unwrap();
    assert_eq!("available", task["record"]["state"]);

    let transition = case.url(&format!("/tasks/{record}/$transition"));
    let missing = case
        .client
        .post(&transition)
        .json(&json!({"verb": "commence"}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::PRECONDITION_REQUIRED, missing.status());
    let stale = case
        .client
        .post(&transition)
        .header("If-Match", "\"999\"")
        .json(&json!({"verb": "commence"}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::PRECONDITION_FAILED, stale.status());
    let moved = case
        .client
        .post(&transition)
        .header("If-Match", &etag)
        .json(&json!({"verb": "commence"}))
        .send()
        .await
        .unwrap();
    let new_tag = moved
        .headers()
        .get("etag")
        .map(|tag| tag.to_str().unwrap().to_owned());
    let (status, moved) = answer(moved).await;
    assert_eq!(StatusCode::OK, status, "{moved}");
    let new_tag = new_tag.unwrap();
    assert_eq!("underway", moved["record"]["state"]);
    assert_ne!(etag, new_tag);
    let replayed = case
        .client
        .post(&transition)
        .header("If-Match", &etag)
        .json(&json!({"verb": "finish"}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::PRECONDITION_FAILED, replayed.status());

    let (status, history) = case.get(&format!("/executions/{execution}/history")).await;
    assert_eq!(StatusCode::OK, status);
    let events = history.as_array().unwrap();
    let sequences: Vec<i64> = events
        .iter()
        .map(|event| event["sequence"].as_i64().unwrap())
        .collect();
    assert_eq!(
        (1..=i64::try_from(events.len()).unwrap()).collect::<Vec<_>>(),
        sequences
    );
    assert!(
        events
            .iter()
            .any(|event| event["event"]["_type"] == "TASK_TRANSITION_EVENT"
                && event["event"]["transition"] == "commence")
    );
    assert!(
        case.records
            .records()
            .iter()
            .any(|record| record.accessor.subject == NURSE),
        "the caller's reads of the patient are recorded in their name"
    );
}

#[tokio::test]
async fn a_caller_who_reads_no_ehr_of_an_execution_sees_none_of_it() {
    const CASE: &str = "a_caller_who_reads_no_ehr_of_an_execution_sees_none_of_it";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(unread())).await;
}

async fn unread() {
    let case = Box::pin(case()).await;
    let plan = work_plan("1.0.0", "API note");
    let (_, loaded) = case.post("/artefacts", &plan).await;
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &hash).await;
    let subject = case.subject();
    let (status, created) = case
        .post(
            "/executions",
            &json!({"definition": hash, "subjects": [subject], "time_zone": "Europe/Amsterdam"}),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["executions"][0].as_str().unwrap().to_owned();
    for path in [
        format!("/executions/{execution}"),
        format!("/executions/{execution}/history"),
    ] {
        let response = case
            .client
            .get(format!("{}{BASE}{path}", case.outsider))
            .send()
            .await
            .unwrap();
        let (status, refused) = answer(response).await;
        assert_eq!(StatusCode::NOT_FOUND, status, "{path}: {refused}");
        assert_eq!("https://ferrotask.eu/problems/not-found", refused["type"]);
    }
}

#[tokio::test]
async fn the_execution_operations_run_through_the_rest_api() {
    const CASE: &str = "the_execution_operations_run_through_the_rest_api";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(operations())).await;
}

/// The number of work plan executions the store holds.
async fn executions(stores: &Stores) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM work_plan_execution")
        .fetch_one(stores.owner.pool())
        .await
        .unwrap()
}

/// The status of the execution `uid` as `get_execution` reads it.
async fn status_of(case: &Case, uid: &str) -> String {
    let (status, read) = case.get(&format!("/executions/{uid}")).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    read["work_plan"]["record"]["status"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The state of the task of item `item` in the execution `uid`.
async fn task_state(case: &Case, uid: &str, item: &str) -> (String, String) {
    let (_, read) = case.get(&format!("/executions/{uid}")).await;
    let record = &read["item_executions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["record"]["item_id"] == item)
        .unwrap()["record"];
    (
        record["uid"]["value"].as_str().unwrap().to_owned(),
        record["state"].as_str().unwrap().to_owned(),
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each operation where it happens"
)]
async fn operations() {
    let case = Box::pin(case()).await;
    let (_, loaded) = case
        .post("/artefacts", &work_plan("1.0.0", "API note"))
        .await;
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &hash).await;
    let subject = case.subject();

    let mut unknown = subject.clone();
    unknown["external_ref"]["id"]["value"] = json!("no-such-person");
    let before = executions(&case.stores).await;
    let (status, refused) = case
        .post(
            "/executions",
            &json!({"definition": hash, "subjects": [subject, unknown], "time_zone": "Europe/Amsterdam"}),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!(
        before,
        executions(&case.stores).await,
        "a subject that does not resolve creates none"
    );
    let (status, created) = case
        .post(
            "/executions",
            &json!({"definition": hash, "subjects": [subject, subject, subject], "time_zone": "Europe/Amsterdam"}),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let uids: Vec<String> = created["executions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|uid| uid.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(3, uids.len());
    assert_eq!(before + 3, executions(&case.stores).await);
    let (first, second, third) = (&uids[0], &uids[1], &uids[2]);

    let (status, refused) = case
        .post(
            &format!("/executions/{first}/$update_execution"),
            &json!({"parameters": [{"name": "nothing", "type": "Integer", "value": 1}]}),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let (status, updated) = case
        .post(
            &format!("/executions/{first}/$update_execution"),
            &json!({"timeline_origin": {"_type": "Iso8601_date_time", "value": "2027-01-04T08:00:00Z"}}),
        )
        .await;
    assert_eq!(StatusCode::NO_CONTENT, status, "{updated}");
    for uid in &uids {
        let (status, _) = case
            .post(&format!("/executions/{uid}/$activate"), &json!({}))
            .await;
        assert_eq!(StatusCode::NO_CONTENT, status);
    }
    let (status, refused) = case
        .post(
            &format!("/executions/{first}/$update_execution"),
            &json!({"timeline_origin": {"_type": "Iso8601_date_time", "value": "2027-01-04T09:00:00Z"}}),
        )
        .await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");

    let (record, _) = task_state(&case, first, "record").await;
    let task = case
        .client
        .get(case.url(&format!("/tasks/{record}")))
        .send()
        .await
        .unwrap();
    let etag = task
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let moved = case
        .client
        .post(case.url(&format!("/tasks/{record}/$transition")))
        .header("If-Match", &etag)
        .json(&json!({"verb": "commence"}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::OK, moved.status());

    let (status, _) = case
        .post(
            &format!("/executions/{first}/$resume_execution"),
            &json!({}),
        )
        .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "an active execution is not resumed"
    );
    let (status, suspended) = case
        .post(
            &format!("/executions/{first}/$suspend_execution"),
            &json!({}),
        )
        .await;
    assert_eq!(StatusCode::NO_CONTENT, status, "{suspended}");
    assert_eq!("suspended", status_of(&case, first).await);
    assert_eq!(
        "suspended",
        task_state(&case, first, "record").await.1,
        "a person's underway task is suspended"
    );
    let (status, _) = case
        .post(
            &format!("/executions/{first}/$suspend_execution"),
            &json!({}),
        )
        .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "a suspended execution is not suspended again"
    );
    let (status, resumed) = case
        .post(
            &format!("/executions/{first}/$resume_execution"),
            &json!({}),
        )
        .await;
    assert_eq!(StatusCode::NO_CONTENT, status, "{resumed}");
    assert_eq!("active", status_of(&case, first).await);
    assert_eq!("underway", task_state(&case, first, "record").await.1);

    let kind = json!({
        "_type": "DV_CODED_TEXT",
        "value": "patient arrived",
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "at1"
        }
    });
    let (status, notified) = case
        .post(
            &format!("/executions/{first}/notification"),
            &json!({"kind": kind}),
        )
        .await;
    assert_eq!(StatusCode::NO_CONTENT, status, "{notified}");
    let (_, history) = case.get(&format!("/executions/{first}/history")).await;
    assert!(
        history
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"]["kind"] == "notification_received"),
        "the notification is recorded"
    );

    let (status, refused) = case
        .post(
            &format!("/executions/{first}/$mark_execution_in_error"),
            &json!({}),
        )
        .await;
    assert_eq!(StatusCode::FORBIDDEN, status, "{refused}");
    assert_eq!(
        "https://ferrotask.eu/problems/not-entitled",
        refused["type"]
    );
    let marked = case
        .client
        .post(format!(
            "{}{BASE}/executions/{first}/$mark_execution_in_error",
            case.corrector
        ))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::NO_CONTENT, marked.status());
    assert_eq!("entered_in_error", status_of(&case, first).await);
    assert_eq!(
        "entered_in_error",
        task_state(&case, first, "record").await.1
    );

    let (_, newer) = case
        .post("/artefacts", &work_plan("1.1.0", "API note"))
        .await;
    let newer = newer["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &newer).await;
    let (status, replaced) = case
        .post(
            &format!("/executions/{second}/$replace_execution"),
            &json!({"definition": newer}),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{replaced}");
    assert_eq!("abandoned", status_of(&case, second).await);
    let replacement = replaced["uid"].as_str().unwrap().to_owned();
    assert_eq!("planned", status_of(&case, &replacement).await);
    let (status, cancelled) = case
        .post(
            &format!("/executions/{replacement}/$cancel_execution"),
            &json!({}),
        )
        .await;
    assert_eq!(StatusCode::NO_CONTENT, status, "{cancelled}");
    assert_eq!("cancelled", status_of(&case, &replacement).await);
    let (status, _) = case
        .post(
            &format!("/executions/{replacement}/$cancel_execution"),
            &json!({}),
        )
        .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "an ended execution is not ended again"
    );

    let (status, abandoned) = case
        .post(
            &format!("/executions/{third}/$abandon_execution"),
            &json!({}),
        )
        .await;
    assert_eq!(StatusCode::NO_CONTENT, status, "{abandoned}");
    assert_eq!("abandoned", status_of(&case, third).await);
}
