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
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::cdr::{CdrPort as _, Template, TemplateId};
use ferrotask_server::api::grant::Grant;
use ferrotask_server::api::{Admission, Admit, Api, BASE, Keys, Operations, Principal, routes};
use ferrotask_server::audit::AccessLog;
use ferrotask_server::audit::cdr::Recorder;
use ferrotask_server::commit::HeldPoints;
use ferrotask_server::declaration::CdrDeclaration;
use ferrotask_server::halt::HaltService;
use ferrotask_server::scheduler::Service;
use ferrotask_server::settings::migrate::run as seed_settings;
use ferrotask_server::settings::rights::Person;
use ferrotask_server::settings::rights::Role;
use ferrotask_server::settings::service::SettingsService;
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

/// The header that names another person for one request, by subject.
pub(crate) const PERSON: &str = "x-test-person";

/// The header that gives that person the clinical approver role.
pub(crate) const APPROVER: &str = "x-test-clinical-approver";

/// The one caller of a server of a case, or the person a request's
/// [`PERSON`] header names, with the clinical approver role under
/// [`APPROVER`], each acting through the server's CDR port.
struct Fixed(Principal);

impl Admit for Fixed {
    fn principal<'a>(&'a self, parts: &'a mut Parts) -> Admission<'a> {
        let mut principal = self.0.clone();
        if let Some(subject) = parts.headers.get(PERSON) {
            let roles = parts
                .headers
                .contains_key(APPROVER)
                .then_some(Role::ClinicalApprover);
            principal.person = Person::new(subject.to_str().unwrap(), roles);
        }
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
    let optional = |id: &str, node: &str| {
        let mut item = task(id, node);
        item["required"] = json!(false);
        item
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
                "members": [record, task("review", "id10")],
                "discretionary_items": [{
                    "_type": "DISCRETIONARY_ITEM",
                    "item": optional("extra", "id11"),
                    "authorised_roles": [ward_nurse()]
                }]
            }
        }]
    })
}

/// The `PERFORMER_SPEC` role the corrector holds and the discretionary
/// item asks for.
fn ward_nurse() -> Value {
    json!({
        "_type": "DV_CODED_TEXT",
        "value": "ward nurse",
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "at20"
        }
    })
}

/// The person with the right to correct records and to assign tasks.
const CORRECTOR: &str = "corrector";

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
pub(crate) fn code(body: &Value) -> &str {
    body["errors"][0]["defining_code"]["code_string"]
        .as_str()
        .unwrap_or_default()
}

pub(crate) struct Case {
    pub(crate) stores: Stores,
    pub(crate) client: reqwest::Client,
    pub(crate) base: String,
    subject_id: String,
    namespace: String,
    pub(crate) ehr_id: String,
    outsider: String,
    pub(crate) admin: String,
    pub(crate) second: String,
    corrector: String,
    servers: Vec<tokio::task::JoinHandle<()>>,
    records: Arc<crate::access::Memory>,
    pub(crate) service: Service,
    pub(crate) log: AccessLog,
    _nowhere: MockServer,
    _token: MockServer,
    pub(crate) cdr: Cdr,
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
    pub(crate) async fn post(&self, path: &str, body: &Value) -> (StatusCode, Value) {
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

    /// A request of `method` on `path` made for the clinical approver
    /// `subject`, or the server's caller when none, with `If-Match` and the
    /// `openehr-audit-details` header when given, asking for the
    /// representation of what it makes; its status, `ETag` and body.
    pub(crate) async fn act(
        &self,
        subject: Option<&str>,
        (method, path): (reqwest::Method, &str),
        (tag, audit): (Option<&str>, Option<&str>),
        body: Option<&Value>,
    ) -> (StatusCode, Option<String>, Value) {
        let mut request = self
            .client
            .request(method, self.url(path))
            .header("Prefer", "return=representation");
        if let Some(subject) = subject {
            request = request.header(PERSON, subject).header(APPROVER, "yes");
        }
        if let Some(tag) = tag {
            request = request.header("If-Match", tag);
        }
        if let Some(audit) = audit {
            request = request.header("openehr-audit-details", audit);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.unwrap();
        let tag = response
            .headers()
            .get("etag")
            .map(|tag| tag.to_str().unwrap().to_owned());
        let (status, body) = answer(response).await;
        (status, tag, body)
    }

    pub(crate) async fn get(&self, path: &str) -> (StatusCode, Value) {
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
/// reaches patient data recorded in `log` in the caller's name, loading a
/// `published` decision module under the keys of `trust`.
async fn serve(
    stores: &Stores,
    service: Service,
    (cdr, trust): (ItsRestCdr, Keyring),
    log: &AccessLog,
) -> (String, tokio::task::JoinHandle<()>) {
    serve_as(
        stores,
        service,
        (cdr, trust),
        log,
        Person::new(NURSE, []),
        Vec::new(),
    )
    .await
}

/// Serves the API as [`serve`] does, for `nurse`, with the settings and
/// halt routes' services.
pub(crate) async fn serve_as(
    stores: &Stores,
    service: Service,
    (cdr, trust): (ItsRestCdr, Keyring),
    log: &AccessLog,
    nurse: Person,
    roles: Vec<Value>,
) -> (String, tokio::task::JoinHandle<()>) {
    let recorder = Recorder::new(
        log.clone(),
        ferrotask_server::audit::step::operator(&nurse, None),
        || Some(url::Url::parse(crate::access::ORIGIN).unwrap()),
    );
    let lane = stores.lane(&stores.application);
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    let kek = Arc::new(Kek::new("kek-a", &[0x4b; 32]).unwrap());
    let operations = Operations {
        settings: SettingsService::new(
            stores.application.clone(),
            Arc::clone(&lane),
            "ferrotask-admin",
            CdrDeclaration::default(),
            log.clone(),
        ),
        halts: HaltService::new(stores.application.clone(), Arc::clone(&lane), log.clone()),
        held: HeldPoints::new(
            stores.application.clone(),
            Arc::clone(&lane),
            service.cdr().clone(),
            Arc::clone(&kek),
        ),
        contests: ferrotask_server::contest::Contests::new(
            stores.application.clone(),
            Arc::clone(&kek),
            Arc::clone(&lane),
            log.clone(),
            "ferrotask-service",
        ),
        mappings: ferrotask_server::user_mapping::UserMappings::new(
            stores.application.clone(),
            Arc::clone(&lane),
            None,
        ),
    };
    let api = Api::new(
        Arc::new(Fixed(Principal {
            person: nurse,
            actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
            roles: roles
                .into_iter()
                .map(|role| serde_json::from_value(role).unwrap())
                .collect(),
            cdr: recorder.wrap(cdr),
            grant: Grant::from_claim(
                "user/plan-*.cruds user/module-*.cruds user/execution-*.cruds user/task-*.cruds \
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
            kek,
            lookup: Arc::new(
                LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap(),
            ),
        },
    );
    let app = Router::new().nest(
        BASE,
        routes().router(api.with_operations(operations).with_module_trust(trust)),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, server)
}

pub(crate) async fn case() -> Case {
    Box::pin(trusting(|_served| Keyring::new())).await
}

/// A case whose caller's server loads a `published` decision module under
/// the keys `trust` gives for the bytes the CDR serves as the seed's
/// template.
pub(crate) async fn trusting(trust: impl FnOnce(&[u8]) -> Keyring) -> Case {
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
    let opt = match adapter(&cdr)
        .template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
        .await
    {
        Ok(Template::Adl14(xml)) => xml.into_bytes(),
        _ => ferrotask_testkit::seed::TEMPLATE.as_bytes().to_vec(),
    };
    let case_service = service.clone();
    let (base, server) = serve(&stores, service.clone(), (adapter(&cdr), trust(&opt)), &log).await;
    let nowhere = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(404))
        .mount(&nowhere)
        .await;
    let (outsider, other) = serve(
        &stores,
        service.clone(),
        (adapter_at(&nowhere.uri()), Keyring::new()),
        &log,
    )
    .await;
    let (admin, first) = serve_as(
        &stores,
        service.clone(),
        (adapter(&cdr), Keyring::new()),
        &log,
        Person::new("admin-1", [Role::Administrator, Role::ClinicalApprover]),
        Vec::new(),
    )
    .await;
    let (second, other_admin) = serve_as(
        &stores,
        service.clone(),
        (adapter(&cdr), Keyring::new()),
        &log,
        Person::new("admin-2", [Role::Administrator]),
        Vec::new(),
    )
    .await;
    let (corrector, third) = serve_as(
        &stores,
        service,
        (adapter(&cdr), Keyring::new()),
        &log,
        Person::new(CORRECTOR, [Role::RecordCorrector, Role::Assigner]),
        vec![ward_nurse()],
    )
    .await;
    let seeded = &seed.ehrs[0].subject;
    Case {
        stores,
        client: reqwest::Client::new(),
        base,
        subject_id: seeded.id().to_owned(),
        ehr_id: seed.ehrs[0].ehr_id.as_str().to_owned(),
        namespace: seeded.namespace().to_owned(),
        outsider,
        admin,
        second,
        corrector,
        servers: vec![server, other, first, other_admin, third],
        records,
        _nowhere: nowhere,
        _token: token,
        service: case_service,
        log,
        cdr,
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

#[tokio::test]
async fn the_settings_and_halts_are_governed_through_the_api() {
    const CASE: &str = "the_settings_and_halts_are_governed_through_the_api";
    if !admitted(CASE) {
        return;
    }
    Box::pin(governed()).await;
}

/// A request of `method` on `path` of `base` with `If-Match` and the
/// `openehr-audit-details` header when given, answering its status, its
/// `ETag` and its body.
pub(crate) async fn send(
    case: &Case,
    base: &str,
    request: (reqwest::Method, &str),
    headers: (Option<&str>, Option<&str>),
    body: Option<&Value>,
) -> (StatusCode, Option<String>, Value) {
    let (method, path) = request;
    let mut builder = case.client.request(method, format!("{base}{BASE}{path}"));
    if let Some(tag) = headers.0 {
        builder = builder.header("If-Match", tag);
    }
    if let Some(audit) = headers.1 {
        builder = builder.header("openehr-audit-details", audit);
    }
    if let Some(body) = body {
        builder = builder.header("Prefer", "return=representation").json(body);
    }
    let response = builder.send().await.unwrap();
    let tag = response
        .headers()
        .get("etag")
        .map(|tag| tag.to_str().unwrap().to_owned());
    let (status, body) = answer(response).await;
    (status, tag, body)
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each step where it happens"
)]
async fn governed() {
    use reqwest::Method;
    let case = Box::pin(case()).await;
    let (admin, second) = (case.admin.clone(), case.second.clone());
    let none = (None, None);

    let (status, _, groups) = send(&case, &admin, (Method::GET, "/setting"), none, None).await;
    assert_eq!(StatusCode::OK, status, "{groups}");
    assert_ne!(Some(0), groups.as_array().map(Vec::len));
    let (status, tag, limits) =
        send(&case, &admin, (Method::GET, "/setting/limits"), none, None).await;
    assert_eq!(StatusCode::OK, status, "{limits}");
    let tag = tag.unwrap();
    let mut value = limits["value"].clone();
    value["per_api_client"] = json!(value["per_api_client"].as_u64().unwrap() + 1);
    let change = (Method::POST, "/setting/limits/change_request");
    let (status, _, missing) = send(&case, &admin, change.clone(), none, Some(&value)).await;
    assert_eq!(StatusCode::BAD_REQUEST, status);
    assert_eq!("P-IF-MATCH", code(&missing));
    let (status, _, _) = send(
        &case,
        &admin,
        change.clone(),
        (Some("\"limits::0\""), None),
        Some(&value),
    )
    .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status);
    let (status, new_tag, at_once) =
        send(&case, &admin, change, (Some(&tag), None), Some(&value)).await;
    assert_eq!(
        StatusCode::OK,
        status,
        "an operational change applies at once: {at_once}"
    );
    assert_ne!(Some(tag), new_tag);

    let (_, roles_tag, roles) =
        send(&case, &admin, (Method::GET, "/setting/roles"), none, None).await;
    let mut widened = roles["value"].clone();
    widened["operator"] = json!("ops");
    let propose = (Method::POST, "/setting/roles/change_request");
    let (status, request_tag, proposed) = send(
        &case,
        &admin,
        propose.clone(),
        (roles_tag.as_deref(), None),
        Some(&widened),
    )
    .await;
    assert_eq!(
        StatusCode::CREATED,
        status,
        "a security change waits: {proposed}"
    );
    let id = proposed["uid"].as_i64().unwrap();
    let request_tag = request_tag.unwrap();
    let (status, _, open) = send(&case, &admin, (Method::GET, "/change_request"), none, None).await;
    assert_eq!(StatusCode::OK, status);
    assert!(open.as_array().unwrap().iter().any(|row| row["uid"] == id));
    let path = format!("/change_request/{id}/decision");
    let approve = json!({"state": "approved"});
    let (status, _, own) = send(
        &case,
        &admin,
        (Method::POST, &path),
        (Some(&request_tag), None),
        Some(&approve),
    )
    .await;
    assert_eq!(
        StatusCode::FORBIDDEN,
        status,
        "a proposer never approves: {own}"
    );
    let (status, _, _) = send(&case, &second, (Method::POST, &path), none, Some(&approve)).await;
    assert_eq!(StatusCode::BAD_REQUEST, status);
    let (status, _, decided) = send(
        &case,
        &second,
        (Method::POST, &path),
        (Some(&request_tag), None),
        Some(&approve),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{decided}");
    assert_eq!("approved", decided["state"]);
    let (status, _, _) = send(
        &case,
        &admin,
        (Method::GET, &format!("/change_request/{id}")),
        none,
        None,
    )
    .await;
    assert_eq!(StatusCode::NOT_FOUND, status);
    let (_, roles_tag, _) = send(&case, &admin, (Method::GET, "/setting/roles"), none, None).await;
    widened["operator"] = json!("ops-2");
    let (status, withdraw_tag, again) = send(
        &case,
        &admin,
        propose,
        (roles_tag.as_deref(), None),
        Some(&widened),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{again}");
    let withdraw = format!("/change_request/{}", again["uid"]);
    let (status, _, _) = send(
        &case,
        &admin,
        (Method::DELETE, &withdraw),
        (withdraw_tag.as_deref(), None),
        None,
    )
    .await;
    assert_eq!(StatusCode::NO_CONTENT, status);

    let (status, safe_tag, safe) =
        send(&case, &admin, (Method::GET, "/safe_mode"), none, None).await;
    assert_eq!(
        (StatusCode::OK, false),
        (status, safe["safe_mode"].as_bool().unwrap())
    );
    let (status, _, _) = send(
        &case,
        &admin,
        (Method::DELETE, "/safe_mode"),
        (safe_tag.as_deref(), None),
        None,
    )
    .await;
    assert_eq!(
        StatusCode::NOT_FOUND,
        status,
        "the store is not in safe mode"
    );
    let halt = json!({"reason": "recall of lot 7"});
    let (status, halt_tag, set) =
        send(&case, &admin, (Method::POST, "/halt"), none, Some(&halt)).await;
    assert_eq!(StatusCode::CREATED, status, "{set}");
    let (status, _, halts) = send(&case, &admin, (Method::GET, "/halt"), none, None).await;
    assert_eq!(
        (StatusCode::OK, true),
        (status, halts["global"].as_bool().unwrap())
    );
    let release = (Method::DELETE, "/halt/global");
    let (status, _, _) = send(
        &case,
        &admin,
        release.clone(),
        (halt_tag.as_deref(), None),
        None,
    )
    .await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "a release records its reason"
    );
    let (status, _, _) = send(
        &case,
        &admin,
        release,
        (
            halt_tag.as_deref(),
            Some("description.value=\"lot 7 cleared\""),
        ),
        None,
    )
    .await;
    assert_eq!(StatusCode::NO_CONTENT, status);
    let (status, _, _) = send(&case, &admin, (Method::GET, "/halt/global"), none, None).await;
    assert_eq!(StatusCode::NOT_FOUND, status);
    let (status, _, held) = send(&case, &admin, (Method::GET, "/held_commit"), none, None).await;
    assert_eq!(
        (StatusCode::OK, Some(0)),
        (status, held.as_array().map(Vec::len))
    );
    let unknown = format!("/held_commit/{}/decision", uuid::Uuid::nil());
    let (status, _, _) = send(
        &case,
        &admin,
        (Method::POST, &unknown),
        none,
        Some(&json!({"outcome": "release", "reason": "checked"})),
    )
    .await;
    assert_eq!(StatusCode::NOT_FOUND, status);
}

/// A request of `method` to `path` on the API at `base`, with `If-Match`
/// when given, answered with its status, body and entity tag.
async fn call(
    case: &Case,
    base: &str,
    method: reqwest::Method,
    path: &str,
    tag: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value, Option<String>) {
    let mut request = case
        .client
        .request(method, format!("{base}{BASE}{path}"))
        .header("Prefer", "return=representation");
    if let Some(tag) = tag {
        request = request.header("If-Match", tag);
    }
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = request.send().await.unwrap();
    let etag = response
        .headers()
        .get("etag")
        .map(|tag| tag.to_str().unwrap().to_owned());
    let (status, body) = answer(response).await;
    (status, body, etag)
}

/// The uid and state of the item execution of item `item` in `execution`.
async fn item(case: &Case, execution: &str, item: &str) -> (String, String) {
    let (_, read) = case.tree(execution).await;
    let found = read["item_executions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["item_id"] == item)
        .unwrap();
    (
        found["uid"]["value"].as_str().unwrap().to_owned(),
        found["state"].as_str().unwrap().to_owned(),
    )
}

fn coded(code: &str) -> Value {
    json!({
        "_type": "DV_CODED_TEXT",
        "value": code,
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": code
        }
    })
}

#[tokio::test]
async fn the_execution_and_task_operations_run_on_the_binding() {
    const CASE: &str = "the_execution_and_task_operations_run_on_the_binding";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(operations())).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each operation where it happens"
)]
async fn operations() {
    use reqwest::Method;
    let case = Box::pin(case()).await;
    let (_, loaded) = case
        .post("/definition/proc", &work_plan("1.0.0", "API note"))
        .await;
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    let base = case.base.clone();
    let corrector = case.corrector.clone();

    let (_, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    let first = created["uid"].as_str().unwrap().to_owned();
    let path = format!("/work_plan_execution/{first}");
    let tag = case.tag(&path).await;
    let (_, record, _) = call(&case, &base, Method::GET, &path, None, None).await;
    let mut changed = record.clone();
    changed["timeline_origin"] =
        json!({"_type": "Iso8601_date_time", "value": "2027-01-04T08:00:00Z"});
    let (status, _, missing) = call(&case, &base, Method::PUT, &path, None, Some(&changed)).await;
    assert_eq!(
        (StatusCode::BAD_REQUEST, None),
        (status, missing),
        "If-Match is required"
    );
    let mut other = changed.clone();
    other["time_zone"] = json!("Europe/Paris");
    let (status, refused, _) =
        call(&case, &base, Method::PUT, &path, Some(&tag), Some(&other)).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let (status, updated, _) =
        call(&case, &base, Method::PUT, &path, Some(&tag), Some(&changed)).await;
    assert_eq!(StatusCode::OK, status, "{updated}");
    assert_eq!("2027-01-04T08:00:00Z", updated["timeline_origin"]["value"]);
    let (status, _, _) = call(&case, &base, Method::PUT, &path, Some(&tag), Some(&changed)).await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status, "a stale tag");

    let tag = case.tag(&path).await;
    let (status, _) = case.activate(&first, &tag).await;
    assert_eq!(StatusCode::CREATED, status);
    let status_path = format!("{path}/status");
    let (record, _) = item(&case, &first, "record").await;
    let task = format!("/task_execution/{record}");

    let tag = case.tag(&task).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{task}/allocation"),
        Some(&tag),
        Some(&json!({"kind": "assigned"})),
    )
    .await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "an assignment names its owner: {refused}"
    );
    let (status, claimed, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{task}/allocation"),
        Some(&tag),
        Some(&json!({"kind": "claimed"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{claimed}");
    assert!(claimed["owner"].is_object(), "{claimed}");
    let (status, _, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{task}/allocation"),
        Some(&tag),
        Some(&json!({"kind": "released"})),
    )
    .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status);
    let tag = case.tag(&task).await;
    let (status, set, _) = call(
        &case,
        &base,
        Method::PUT,
        &format!("{task}/business_status"),
        Some(&tag),
        Some(&coded("in_transit")),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{set}");
    assert_eq!("in_transit", set["business_status"]["value"]);
    let tag = case.tag(&task).await;
    let (status, set, _) = call(
        &case,
        &base,
        Method::PUT,
        &format!("{task}/priority"),
        Some(&tag),
        Some(&coded("urgent")),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{set}");
    assert_eq!("urgent", set["priority"]["value"]);
    let tag = case.tag(&task).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::DELETE,
        &format!("{task}/priority"),
        Some(&tag),
        None,
    )
    .await;
    assert_eq!(StatusCode::NOT_FOUND, status, "no pin to clear: {refused}");
    let tag = case.tag(&task).await;
    let new_owner = json!({"kind": "reassigned", "owner": {"_type": "PARTY_SELF", "external_ref": {
        "_type": "PARTY_REF", "namespace": "local", "type": "PERSON",
        "id": {"_type": "GENERIC_ID", "value": "nurse-b", "scheme": "local"}}}});
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{task}/allocation"),
        Some(&tag),
        Some(&new_owner),
    )
    .await;
    assert_eq!(StatusCode::FORBIDDEN, status, "{refused}");
    let (status, reassigned, _) = call(
        &case,
        &corrector,
        Method::POST,
        &format!("{task}/allocation"),
        Some(&tag),
        Some(&new_owner),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{reassigned}");

    let (body, _) = item(&case, &first, "body").await;
    let group = format!("/group_execution/{body}");
    let scope = case.tag(&group).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{group}/discretionary_item"),
        Some(&scope),
        Some(&json!({"item_id": "extra"})),
    )
    .await;
    assert_eq!(
        StatusCode::FORBIDDEN,
        status,
        "a caller without the role: {refused}"
    );
    let (status, refused, _) = call(
        &case,
        &corrector,
        Method::POST,
        &format!("{group}/discretionary_item"),
        Some(&scope),
        Some(&json!({"item_id": "nothing"})),
    )
    .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let (status, added, _) = call(
        &case,
        &corrector,
        Method::POST,
        &format!("{group}/discretionary_item"),
        Some(&scope),
        Some(&json!({"item_id": "extra"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{added}");
    let (status, _, _) = call(
        &case,
        &corrector,
        Method::POST,
        &format!("{group}/discretionary_item"),
        Some(&scope),
        Some(&json!({"item_id": "extra"})),
    )
    .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status, "a stale scope tag");

    let (status, notified, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{path}/notification"),
        None,
        Some(&json!({"kind": "at1"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{notified}");

    let tag = case.tag(&path).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &status_path,
        Some(&tag),
        Some(&json!({"to_status": "planned"})),
    )
    .await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");
    let tag = case.tag(&path).await;
    let (status, suspended, _) = call(
        &case,
        &base,
        Method::POST,
        &status_path,
        Some(&tag),
        Some(&json!({"to_status": "suspended"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{suspended}");
    assert_eq!("suspended", suspended["status"]);
    let tag = case.tag(&path).await;
    let (status, resumed, _) = call(
        &case,
        &base,
        Method::POST,
        &status_path,
        Some(&tag),
        Some(&json!({"to_status": "active"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{resumed}");
    assert_eq!("active", resumed["status"]);

    let tag = case.tag(&path).await;
    let (status, abandoned, _) = call(
        &case,
        &base,
        Method::POST,
        &status_path,
        Some(&tag),
        Some(&json!({"to_status": "abandoned"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{abandoned}");
    let (status, holds) = case.get(&task).await;
    assert_eq!(StatusCode::OK, status);
    let hold: Option<String> =
        sqlx::query_scalar("SELECT hold_id FROM hold WHERE task_execution = $1")
            .bind(&record)
            .fetch_optional(case.stores.owner.pool())
            .await
            .unwrap();
    if let Some(hold) = hold {
        let hold_path = format!("/hold/{hold}");
        let tag = case.tag(&hold_path).await;
        let (status, refused, _) = call(
            &case,
            &base,
            Method::POST,
            &format!("{hold_path}/acknowledgement"),
            Some(&tag),
            None,
        )
        .await;
        assert_eq!(
            StatusCode::FORBIDDEN,
            status,
            "neither owner nor assigner: {refused}"
        );
        let (status, acknowledged, _) = call(
            &case,
            &corrector,
            Method::POST,
            &format!("{hold_path}/acknowledgement"),
            Some(&tag),
            None,
        )
        .await;
        assert_eq!(StatusCode::CREATED, status, "{acknowledged}");
    } else {
        assert_ne!(
            "underway", holds["state"],
            "an unstarted task ends with the execution"
        );
    }
    let tag = case.tag(&task).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        "/task_execution",
        Some(&tag),
        Some(&json!({"retry_of": {"_type": "HIER_OBJECT_ID", "value": record}})),
    )
    .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "the group of the task ended: {refused}"
    );

    let (_, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    let second = created["uid"].as_str().unwrap().to_owned();
    let second_path = format!("/work_plan_execution/{second}");
    let tag = case.tag(&second_path).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{second_path}/status"),
        Some(&tag),
        Some(&json!({"to_status": "entered_in_error"})),
    )
    .await;
    assert_eq!(StatusCode::FORBIDDEN, status, "{refused}");
    let (status, marked, _) = call(
        &case,
        &corrector,
        Method::POST,
        &format!("{second_path}/status"),
        Some(&tag),
        Some(&json!({"to_status": "entered_in_error"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{marked}");

    let (_, newer) = case
        .post("/definition/proc", &work_plan("1.1.0", "API note"))
        .await;
    approve(&case.stores, newer["content_hash"].as_str().unwrap()).await;
    let (_, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    let third = created["uid"].as_str().unwrap().to_owned();
    let third_path = format!("/work_plan_execution/{third}");
    let tag = case.tag(&third_path).await;
    let (status, _) = case.activate(&third, &tag).await;
    assert_eq!(StatusCode::CREATED, status);
    let tag = case.tag(&third_path).await;
    let replacing = json!({
        "definition": {"_type": "DEFINITION_ID", "value": definition_id("1.1.0")},
        "time_zone": "Europe/Amsterdam",
        "replaces": {"_type": "HIER_OBJECT_ID", "value": third}
    });
    let (status, replaced, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("/ehr/{}/work_plan_execution", case.ehr_id),
        Some(&tag),
        Some(&replacing),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{replaced}");
    let (_, old) = case.get(&third_path).await;
    assert_eq!("abandoned", old["status"]);
    let tag = case.tag(&third_path).await;
    let (status, _, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{third_path}/status"),
        Some(&tag),
        Some(&json!({"to_status": "cancelled"})),
    )
    .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "an ended execution is not ended again"
    );

    let (status, listed) = case
        .get("/work_plan_execution?status=abandoned,entered_in_error")
        .await;
    assert_eq!(StatusCode::OK, status, "{listed}");
    let uids: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["uid"]["value"].as_str().unwrap())
        .collect();
    assert!(
        uids.contains(&first.as_str())
            && uids.contains(&second.as_str())
            && !uids.contains(&replaced["uid"].as_str().unwrap_or_default()),
        "{listed}"
    );
    let (status, mine) = case
        .get(&format!("/ehr/{}/work_plan_execution?fetch=1", case.ehr_id))
        .await;
    assert_eq!(
        (StatusCode::OK, 1),
        (status, mine.as_array().unwrap().len()),
        "{mine}"
    );
    let (status, queried, _) = call(
        &case,
        &base,
        Method::POST,
        "/work_plan_execution/query",
        None,
        Some(&json!({"statuses": ["entered_in_error"]})),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{queried}");
    assert_eq!(
        json!([second]),
        json!(
            queried
                .as_array()
                .unwrap()
                .iter()
                .map(|record| record["uid"]["value"].clone())
                .collect::<Vec<_>>()
        )
    );
    let (status, refused) = case.get("/work_plan_execution?colour=red").await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{refused}");
    let (status, unseen) = answer(
        case.client
            .get(format!("{}{BASE}/work_plan_execution", case.outsider))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        (StatusCode::OK, json!([])),
        (status, unseen),
        "a caller who reads no EHR lists none"
    );
    let (status, counts) = case.get("/population?status=entered_in_error").await;
    assert_eq!(StatusCode::OK, status, "{counts}");
    assert!(
        counts
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["status"] == "entered_in_error" && row["count"] == 1),
        "{counts}"
    );

    let (_, tree) = case.tree(&first).await;
    let plan = tree["task_plan_executions"][0]["uid"]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, read, tag) = call(
        &case,
        &base,
        Method::GET,
        &format!("/task_plan_execution/{plan}"),
        None,
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert!(tag.is_some());
    let head = tree["work_plan_execution"]["history_head"]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, segment) = case.get(&format!("/history_segment/{head}")).await;
    assert_eq!(StatusCode::OK, status, "{segment}");
    let events = segment["events"].as_array().unwrap().len();
    assert!(events > 0, "{segment}");
    let (status, window) = case
        .get(&format!("{path}/history?from_sequence=2&to_sequence=3"))
        .await;
    assert_eq!(StatusCode::OK, status, "{window}");
    assert_eq!(
        vec![2, 3],
        window
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["sequence"].as_i64().unwrap())
            .collect::<Vec<_>>()
    );
    let (status, within) = case.get(&format!("{path}/history?segment={head}")).await;
    assert_eq!(
        (StatusCode::OK, events),
        (status, within.as_array().unwrap().len()),
        "{within}"
    );
}

#[tokio::test]
async fn a_change_set_applies_every_member_or_none_and_is_kept() {
    const CASE: &str = "a_change_set_applies_every_member_or_none_and_is_kept";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(change_sets())).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each change set where it is applied"
)]
async fn change_sets() {
    use reqwest::Method;
    let case = Box::pin(case()).await;
    let mut plan = work_plan("2.0.0", "API note");
    let members = plan["plans"][0]["body"]["members"].as_array_mut().unwrap();
    members.reverse();
    let (_, loaded) = case.post("/definition/proc", &plan).await;
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    let (_, loaded) = case
        .post("/definition/proc", &work_plan("1.0.0", "API note"))
        .await;
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    let base = case.base.clone();
    let creation = |version: &str| {
        json!({"change": {
            "_type": "CREATE_WORK_PLAN_EXECUTION",
            "definition": {"_type": "DEFINITION_ID", "value": definition_id(version)},
            "subject": case.subject(),
            "time_zone": "Europe/Amsterdam"
        }})
    };

    let (status, refused) = case.post("/change_set", &json!({"members": []})).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let (status, made) = case
        .post(
            "/change_set",
            &json!({"members": [creation("2.0.0"), creation("1.0.0")]}),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{made}");
    let set = made["uid"]["value"].as_str().unwrap().to_owned();
    let results: Vec<String> = made["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|member| member["result"]["value"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(2, results.len(), "{made}");
    let (status, kept) = case.get(&format!("/change_set/{set}")).await;
    assert_eq!((StatusCode::OK, &made), (status, &kept));
    let (status, _) = answer(
        case.client
            .get(format!("{}{BASE}/change_set/{set}", case.outsider))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        StatusCode::NOT_FOUND,
        status,
        "a caller who reads none of its members"
    );

    let (coordinated, committing) = (results[0].clone(), results[1].clone());
    for execution in [&coordinated, &committing] {
        let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
        let (status, _) = case.activate(execution, &tag).await;
        assert_eq!(StatusCode::CREATED, status);
    }
    let (review, _) = item(&case, &coordinated, "review").await;
    let (record, _) = item(&case, &committing, "record").await;
    let review_tag = case.tag(&format!("/task_execution/{review}")).await;
    let record_tag = case.tag(&format!("/task_execution/{record}")).await;
    let allocation = |task: &str, tag: &str| {
        json!({
            "target": {"_type": "HIER_OBJECT_ID", "value": task},
            "preceding_version": tag,
            "change": {"_type": "UPDATE_ALLOCATION", "kind": "claimed"}
        })
    };
    let (_, before) = case.get("/work_plan_execution").await;
    let (status, refused) = case
        .post(
            "/change_set",
            &json!({"members": [creation("2.0.0"), allocation(&review, &review_tag), allocation(&record, &record_tag)]}),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!("P-COORDINATION", code(&refused), "{refused}");
    assert_eq!(json!(["/members/2"]), refused["validationErrors"]);
    let (_, after) = case.get("/work_plan_execution").await;
    assert_eq!(
        before, after,
        "a refused change set applies none of its members"
    );
    assert_eq!(
        review_tag,
        case.tag(&format!("/task_execution/{review}")).await
    );

    let (status, refused) = case
        .post(
            "/change_set",
            &json!({"members": [allocation(&review, &review_tag), allocation(&review, &review_tag)]}),
        )
        .await;
    assert_eq!(
        StatusCode::UNPROCESSABLE_ENTITY,
        status,
        "a task named twice: {refused}"
    );
    let (status, claimed) = case
        .post(
            "/change_set",
            &json!({"members": [allocation(&review, &review_tag)]}),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{claimed}");
    let event = claimed["members"][0]["result"]["value"].as_str().unwrap();
    assert!(event.starts_with(&format!("{coordinated}::")), "{claimed}");
    let (status, stale) = case
        .post(
            "/change_set",
            &json!({"members": [allocation(&review, &review_tag)]}),
        )
        .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status, "{stale}");
    let tag = case.tag(&format!("/task_execution/{review}")).await;
    let (status, moved, _) = call(
        &case,
        &base,
        Method::POST,
        "/change_set",
        None,
        Some(&json!({"members": [{
            "target": {"_type": "HIER_OBJECT_ID", "value": review},
            "preceding_version": tag,
            "change": {"_type": "UPDATE_TASK_TRANSITION", "transition": "commence"}
        }]})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{moved}");
    let (_, task) = case.get(&format!("/task_execution/{review}")).await;
    assert_eq!("underway", task["state"], "{task}");
}

/// A work plan at `version` whose body is one choice group `pick` of
/// `kind`, between a `big` branch guarded by `target_volume > 100` and a
/// `small` default, on a patient-derived parameter.
fn choosing(version: &str, kind: &str) -> Value {
    let mut plan = work_plan(version, "API choice");
    let branch = |id: &str, default: bool| {
        let mut branch = json!({
            "_type": "CHOICE_BRANCH",
            "id": id,
            "is_default": default && kind == "condition",
            "body": {
                "_type": "PERFORMABLE_TASK",
                "id": format!("{id}_task"),
                "archetype_node_id": "id12",
                "name": {"_type": "DV_TEXT", "value": id},
                "required": true
            }
        });
        if kind == "condition" && !default {
            branch["condition"] = json!({
                "_type": "BOOLEAN_CONTEXT_EXPRESSION",
                "expression": "target_volume > 100",
                "type": "Boolean"
            });
        }
        branch
    };
    plan["context"] = json!([{
        "_type": "PARAMETER_VARIABLE",
        "name": "target_volume",
        "type": "Integer",
        "patient_derived": true,
        "is_mandatory": true
    }]);
    plan["plans"][0]["body"]["members"] = json!([{
        "_type": "CHOICE_GROUP",
        "id": "pick",
        "archetype_node_id": "id13",
        "name": {"_type": "DV_TEXT", "value": "pick"},
        "required": true,
        "choice_kind": kind,
        "branches": [branch("big", false), branch("small", true)],
        "override": "prohibited",
        "confirmation": "required"
    }]);
    plan
}

#[tokio::test]
async fn a_branch_is_chosen_and_a_proposal_decided_on_the_binding() {
    const CASE: &str = "a_branch_is_chosen_and_a_proposal_decided_on_the_binding";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(choices())).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each decision where it is made"
)]
async fn choices() {
    use reqwest::Method;
    let case = Box::pin(case()).await;
    let base = case.base.clone();
    let volume = json!([{"name": "target_volume", "type": "Integer", "value": 500}]);
    let mut executions = Vec::new();
    for (version, kind) in [("3.0.0", "condition"), ("3.1.0", "performer")] {
        let (status, loaded) = case
            .post("/definition/proc", &choosing(version, kind))
            .await;
        assert_eq!(StatusCode::CREATED, status, "{loaded}");
        approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
        let (status, created) = case
            .create(&definition_id(version), json!({"parameters": volume}))
            .await;
        assert_eq!(StatusCode::CREATED, status, "{created}");
        let execution = created["uid"].as_str().unwrap().to_owned();
        let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
        let (status, activated) = case.activate(&execution, &tag).await;
        assert_eq!(StatusCode::CREATED, status, "{activated}");
        executions.push(execution);
    }

    let proposal: String = sqlx::query_scalar(
        "SELECT proposal_id FROM proposal WHERE execution_id = $1::uuid AND proposal_state = 'pending'",
    )
    .bind(&executions[0])
    .fetch_one(case.stores.owner.pool())
    .await
    .unwrap();
    let path = format!("/proposal/{proposal}");
    let (status, read, tag) = call(&case, &base, Method::GET, &path, None, None).await;
    assert_eq!(
        (StatusCode::OK, "pending"),
        (status, read["state"].as_str().unwrap()),
        "{read}"
    );
    let tag = tag.unwrap();
    let decision = format!("{path}/decision");
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &decision,
        None,
        Some(&json!({"state": "confirmed"})),
    )
    .await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "If-Match is required: {refused}"
    );
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &decision,
        Some(&tag),
        Some(&json!({"state": "withdrawn"})),
    )
    .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let (status, confirmed, _) = call(
        &case,
        &base,
        Method::POST,
        &decision,
        Some(&tag),
        Some(&json!({"state": "confirmed"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{confirmed}");
    assert_eq!("confirmed", confirmed["state"], "{confirmed}");
    let tag = case.tag(&path).await;
    let (status, again, _) = call(
        &case,
        &base,
        Method::POST,
        &decision,
        Some(&tag),
        Some(&json!({"state": "rejected"})),
    )
    .await;
    assert_eq!(StatusCode::CONFLICT, status, "{again}");
    assert_eq!("P-NOT-PENDING", code(&again), "{again}");
    let (_, chosen) = item(&case, &executions[0], "big_task").await;
    assert_ne!("planned", chosen, "the confirmed branch is reached");

    let (pick, _) = item(&case, &executions[1], "pick").await;
    let group = format!("/group_execution/{pick}");
    let scope = case.tag(&group).await;
    let choice = format!("{group}/branch_choice");
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &choice,
        Some(&scope),
        Some(&json!({"branch_id": "nowhere"})),
    )
    .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let (status, made, _) = call(
        &case,
        &base,
        Method::POST,
        &choice,
        Some(&scope),
        Some(&json!({"branch_id": "small"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{made}");
    assert_eq!("small", made["chosen_branch"], "{made}");
    let (status, _, _) = call(
        &case,
        &base,
        Method::POST,
        &choice,
        Some(&scope),
        Some(&json!({"branch_id": "big"})),
    )
    .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status, "a stale scope tag");
}
