// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The REST API, the ITS-REST binding, over the store and the reference
//! CDR (`docs/architecture.md` section 11.1): a work plan loaded, approved,
//! deployed, an execution created under a seeded EHR and activated, read,
//! its first task read and moved with `If-Match`, and its history read,
//! each over HTTP. A stale and a missing `If-Match` are refused, other
//! content under a loaded identifier is refused, and a caller who reads no
//! EHR of the execution sees none of it. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the API's bodies are read and written as JSON, the wire seam"
)]

use std::sync::Arc;

use axum::Router;
use ferrohealth_smart::resource::Honoured;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_server::api::grant::Grant;
use ferrotask_server::api::{Admission, Admit, Api, BASE, Keys, Principal, routes};
use ferrotask_server::audit::AccessLog;
use ferrotask_server::audit::cdr::Recorder;
use ferrotask_server::scheduler::Service;
use ferrotask_server::settings::migrate::run as seed_settings;
use ferrotask_server::settings::rights::Person;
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

/// The one caller every request of a case is made for.
struct Fixed(Principal);

impl Admit for Fixed {
    fn principal<'a>(&'a self, parts: &'a mut Parts) -> Admission<'a> {
        let mut principal = self.0.clone();
        principal.grant = principal.grant.clone().at(parts);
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
            "value": definition_id(version)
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

/// The complete identifier of [`work_plan`] at `version`.
fn definition_id(version: &str) -> String {
    format!("org.example.hospital::openEHR-PROC-WORK_PLAN.api_note.v{version}")
}

/// A deployment of [`work_plan`] at `version` that serves nothing.
fn deploy(version: &str) -> Value {
    json!({
        "definition": {"_type": "DEFINITION_ID", "value": definition_id(version)},
        "settings": {}
    })
}

/// The binding's refusal code an error body carries first.
fn code(body: &Value) -> &str {
    body["errors"][0]["defining_code"]["code_string"]
        .as_str()
        .unwrap_or_default()
}

struct Case {
    stores: Stores,
    client: reqwest::Client,
    base: String,
    subject_id: String,
    namespace: String,
    ehr_id: String,
    outsider: String,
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

    /// A `POST` asking for the representation of what it makes.
    async fn post(&self, path: &str, body: &Value) -> (StatusCode, Value) {
        self.post_as(path, body, "return=representation").await
    }

    /// A `POST` with `prefer` as its `Prefer`.
    async fn post_as(&self, path: &str, body: &Value, prefer: &str) -> (StatusCode, Value) {
        let response = self
            .client
            .post(self.url(path))
            .header("Prefer", prefer)
            .json(body)
            .send()
            .await
            .unwrap();
        answer(response).await
    }

    /// Creates an execution of `definition` for the seeded subject under
    /// its EHR, answering the creation and the execution's uid.
    async fn create(&self, definition: &str, more: Value) -> (StatusCode, Value) {
        let mut body = json!({
            "definition": {"_type": "DEFINITION_ID", "value": definition},
            "subject": self.subject(),
            "time_zone": "Europe/Amsterdam"
        });
        for (name, value) in more.as_object().unwrap() {
            body[name] = value.clone();
        }
        self.post_as(
            &format!("/ehr/{}/work_plan_execution", self.ehr_id),
            &body,
            "return=identifier",
        )
        .await
    }

    /// The entity tag a read of `path` answers.
    async fn tag(&self, path: &str) -> String {
        let response = self.client.get(self.url(path)).send().await.unwrap();
        assert_eq!(StatusCode::OK, response.status(), "{path}");
        response.headers()["etag"].to_str().unwrap().to_owned()
    }

    /// Activates the execution `execution` at the entity tag `tag`.
    async fn activate(&self, execution: &str, tag: &str) -> (StatusCode, Value) {
        let response = self
            .client
            .post(self.url(&format!("/work_plan_execution/{execution}/status")))
            .header("If-Match", tag)
            .json(&json!({"to_status": "active"}))
            .send()
            .await
            .unwrap();
        answer(response).await
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        answer(self.client.get(self.url(path)).send().await.unwrap()).await
    }

    /// A `GET` asking for the execution's records resolved.
    async fn tree(&self, execution: &str) -> (StatusCode, Value) {
        let response = self
            .client
            .get(self.url(&format!("/work_plan_execution/{execution}")))
            .header("Prefer", "return=representation, resolve_refs")
            .send()
            .await
            .unwrap();
        answer(response).await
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
) -> (String, tokio::task::JoinHandle<()>) {
    let nurse = Person::new(NURSE, []);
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
            cdr: recorder.wrap(cdr),
            grant: Grant::from_claim(
                "user/plan-*.cruds user/execution-*.cruds user/task-*.cruds \
                 user/evaluation-*.cruds",
                Honoured::default(),
                None,
            ),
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
    let (base, server) = serve(&stores, service.clone(), adapter(&cdr), &log).await;
    let nowhere = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(404))
        .mount(&nowhere)
        .await;
    let (outsider, other) = serve(&stores, service, adapter_at(&nowhere.uri()), &log).await;
    let seeded = &seed.ehrs[0].subject;
    Case {
        stores,
        client: reqwest::Client::new(),
        base,
        subject_id: seeded.id().to_owned(),
        ehr_id: seed.ehrs[0].ehr_id.as_str().to_owned(),
        namespace: seeded.namespace().to_owned(),
        outsider,
        servers: vec![server, other],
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
    let (status, loaded) = case.post("/definition/proc", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &hash).await;
    let (status, deployed) = case.post("/deployment", &deploy("1.0.0")).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    let parameters = json!([{
        "name": "surgery",
        "type": "Iso8601_date_time",
        "value": "2027-01-05T08:00:00"
    }]);
    let (status, created) = case
        .create(&definition_id("1.0.0"), json!({"parameters": parameters}))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    let (status, read) = case.get(&format!("/work_plan_execution/{execution}")).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!(
        "2027-01-05T08:00:00+01:00", read["timeline_origin"]["value"],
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
        .post("/definition/validation", &json!({"_type": "WORK_PLAN"}))
        .await;
    assert_eq!(StatusCode::OK, status);
    assert_ne!(
        Some(0),
        refused["refusals"].as_array().map(Vec::len),
        "{refused}"
    );

    let plan = work_plan("1.0.0", "API note");
    let (status, loaded) = case.post("/definition/proc", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    assert_eq!("draft", loaded["approval_state"]);
    assert_eq!(json!(["author"]), loaded["authors"]);
    let (status, again) = case.post("/definition/proc", &plan).await;
    assert_eq!(
        (StatusCode::OK, hash.as_str()),
        (status, again["content_hash"].as_str().unwrap())
    );
    let (status, taken) = case
        .post("/definition/proc", &work_plan("1.0.0", "Other"))
        .await;
    assert_eq!(StatusCode::CONFLICT, status);
    assert_eq!("P-IDENTIFIER", code(&taken), "{taken}");
    let (status, read) = case
        .get(&format!("/definition/proc/{}", definition_id("1.0.0")))
        .await;
    assert_eq!(StatusCode::OK, status);
    assert_eq!("WORK_PLAN", read["definition"]["_type"]);

    let (status, unready) = case.post("/deployment", &deploy("1.0.0")).await;
    assert_eq!(StatusCode::CONFLICT, status, "{unready}");
    approve(&case.stores, &hash).await;
    let (status, deployed) = case.post("/deployment", &deploy("1.0.0")).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    assert_eq!(1, deployed["version"]);

    let (status, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, _) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status);
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, again) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CONFLICT, status, "{again}");

    let (status, read) = case.tree(&execution).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!("active", read["work_plan_execution"]["status"]);
    let record = read["item_executions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["item_id"] == "record")
        .unwrap()["uid"]["value"]
        .as_str()
        .unwrap()
        .to_owned();

    let task = case
        .client
        .get(case.url(&format!("/task_execution/{record}")))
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
    assert_eq!("available", task["state"]);

    let transition = case.url(&format!("/task_execution/{record}/transition"));
    let missing = case
        .client
        .post(&transition)
        .json(&json!({"transition": "commence"}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::BAD_REQUEST, missing.status());
    let stale = case
        .client
        .post(&transition)
        .header("If-Match", "\"999\"")
        .json(&json!({"transition": "commence"}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::PRECONDITION_FAILED, stale.status());
    let moved = case
        .client
        .post(&transition)
        .header("If-Match", &etag)
        .header("Prefer", "return=representation")
        .json(&json!({"transition": "commence"}))
        .send()
        .await
        .unwrap();
    let new_tag = moved
        .headers()
        .get("etag")
        .map(|tag| tag.to_str().unwrap().to_owned());
    let (status, moved) = answer(moved).await;
    assert_eq!(StatusCode::CREATED, status, "{moved}");
    let new_tag = new_tag.unwrap();
    assert_eq!("underway", moved["state"]);
    assert_ne!(etag, new_tag);
    let replayed = case
        .client
        .post(&transition)
        .header("If-Match", &etag)
        .json(&json!({"transition": "finish"}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::PRECONDITION_FAILED, replayed.status());

    let (status, history) = case
        .get(&format!("/work_plan_execution/{execution}/history"))
        .await;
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
    assert!(events.iter().any(
        |event| event["_type"] == "TASK_TRANSITION_EVENT" && event["transition"] == "commence"
    ));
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
    let (_, loaded) = case.post("/definition/proc", &plan).await;
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &hash).await;
    let (status, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    for path in [
        format!("/work_plan_execution/{execution}"),
        format!("/work_plan_execution/{execution}/history"),
    ] {
        let response = case
            .client
            .get(format!("{}{BASE}{path}", case.outsider))
            .send()
            .await
            .unwrap();
        let (status, refused) = answer(response).await;
        assert_eq!(StatusCode::NOT_FOUND, status, "{path}: {refused}");
        assert_eq!("P-NOT-FOUND", code(&refused), "{path}");
    }
}

/// A decision record of the case's EHR whose every value is a marker an
/// explanation never answers.
fn decision(
    uid: uuid::Uuid,
    ehr: &str,
) -> openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult {
    serde_json::from_value(json!({
        "_type": "EVALUATION_RESULT",
        "uid": {"_type": "HIER_OBJECT_ID", "value": uid.to_string()},
        "module": {"_type": "MODULE_ID", "value": "org.example::sepsis_screen.v1.2.0"},
        "module_digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "aa"},
        "requested_by": NURSE,
        "clinical_use": true,
        "subject": {"_type": "HIER_OBJECT_ID", "value": ehr},
        "instant": {"_type": "Iso8601_date_time", "value": "2026-12-12T09:00:00Z"},
        "time_zone": "Europe/Amsterdam",
        "tzdb_version": "2026a",
        "engine": "ferrotask",
        "status": "completed",
        "parameters": [{"_type": "NAMED_VALUE", "name": "threshold", "value": "VALUE-PARAMETER"}],
        "inputs": [{
            "_type": "INPUT_RECORD",
            "requirement": "lactate",
            "version_uid": {"_type": "OBJECT_VERSION_ID", "value": format!("{ehr}::ferroehr::1")},
            "entry_position": 1,
            "anchor_time": "VALUE-ANCHOR",
            "digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "bb"}
        }],
        "outputs": [{"_type": "OUTPUT_VALUE", "name": "score", "state": "present", "value": "VALUE-OUTPUT"}]
    }))
    .unwrap()
}

#[tokio::test]
async fn a_decision_is_explained_by_reference_to_a_caller_who_reads_its_ehr() {
    const CASE: &str = "a_decision_is_explained_by_reference_to_a_caller_who_reads_its_ehr";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(explained())).await;
}

async fn explained() {
    use ferrotask_server::evaluation::{Results as _, StoreResults};
    let case = Box::pin(case()).await;
    let uid = uuid::Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_0081);
    StoreResults::new(
        case.stores.application.pool().clone(),
        LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap(),
        Kek::new("kek-a", &[0x4b; 32]).unwrap(),
    )
    .put(&decision(uid, &case.ehr_id), "default")
    .await
    .unwrap();

    let (status, explanation) = case.get(&format!("/decision_record/{uid}")).await;
    assert_eq!(StatusCode::OK, status, "{explanation}");
    let text = explanation.to_string();
    assert!(!text.contains("VALUE-"), "no value is answered: {text}");
    assert_eq!(json!(["threshold"]), explanation["parameters"]);
    assert_eq!(
        format!("{}::ferroehr::1", case.ehr_id),
        explanation["inputs"][0]["version_uid"]
    );
    assert_eq!("present", explanation["outputs"][0]["state"]);

    let response = case
        .client
        .get(format!("{}{BASE}/decision_record/{uid}", case.outsider))
        .send()
        .await
        .unwrap();
    let (status, refused) = answer(response).await;
    assert_eq!(StatusCode::NOT_FOUND, status, "{refused}");
    assert_eq!("B-NOT-FOUND", code(&refused), "{refused}");
    let (status, _) = case
        .get(&format!(
            "/decision_record/{}",
            uuid::Uuid::from_u128(0x0196_f1f4_8c3a_7d2e_9b1a_3c5d_7e9f_0082)
        ))
        .await;
    assert_eq!(StatusCode::NOT_FOUND, status);
}
