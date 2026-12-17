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

mod access;
mod authored;
mod deployed;
mod deployment_lifecycle;
mod deployment_parameters;
mod governance;
mod journeys;
mod operations;
mod operator;

use std::sync::{Arc, LazyLock};

use axum::Router;
use ferrohealth_smart::resource::Honoured;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::cdr::{CdrPort as _, Template, TemplateId};
use ferrotask_server::api::grant::Grant;
use ferrotask_server::api::{Admission, Admit, Api, BASE, Keys, Principal, routes};
use ferrotask_server::audit::AccessLog;
use ferrotask_server::audit::cdr::Recorder;
use ferrotask_server::scheduler::Service;
use ferrotask_server::settings::migrate::run as seed_settings;
use ferrotask_server::settings::rights::Person;
use ferrotask_server::settings::rights::Role;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_testkit::containers::{Cdr, cdr};
use ferrotask_testkit::seed::{Plan, Seeder, TEMPLATE_ID};
use ferrotask_testkit::signer::Signer;
use http::request::Parts;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use reqwest::StatusCode;
use serde_json::{Value, json};
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::commit_e2e::adapter;

/// A CDR port at `url` as [`adapter`] makes one.
pub(crate) fn adapter_at(url: &str) -> ItsRestCdr {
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

/// The header that makes the caller a patient-launched app of the EHR it
/// names, granted only through `patient/` scopes.
pub(crate) const PATIENT: &str = "x-test-patient";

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
        if let Some(ehr) = parts.headers.get(PATIENT) {
            let scope = "patient/execution-*.rs patient/task-*.rs patient/evaluation-*.rs";
            let bound = Honoured {
                backend: false,
                patient: true,
            };
            principal.grant = Grant::from_claim(scope, bound, Some(ehr.to_str().unwrap()));
        }
        principal.grant = principal.grant.clone().at(parts);
        Box::pin(async move { Ok(principal) })
    }
}

/// A work plan whose one plan's body is a sequential group of `record`, a
/// performable task that commits through the CDR's template, and `review`.
pub(crate) fn work_plan(version: &str, name: &str) -> Value {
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
            "lifecycle_state": "release_candidate"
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

/// The publisher of the cases' published definitions, whose key [`case`]
/// trusts, made when the suite runs.
pub(crate) static PUBLISHER: LazyLock<Signer> =
    LazyLock::new(|| Signer::new("org.example.hospital").unwrap());

/// [`work_plan`] published as `id` by `publisher`, with the digest of its
/// canonical form, its signature and an approval of the digest `approved`.
pub(crate) fn published_by(publisher: &Signer, id: &str, approved: &str) -> Value {
    let mut plan = work_plan("1.0.0", "API released");
    plan["definition_id"]["value"] = id.into();
    plan["description"]["lifecycle_state"] = "published".into();
    publisher.publish(&mut plan).unwrap();
    plan["authentication"]["approvals"][0]["digest"]["value"] = approved.into();
    plan
}

/// [`work_plan`] published as [`published_by`] does, by [`PUBLISHER`].
fn published(id: &str, approved: &str) -> Value {
    published_by(&PUBLISHER, id, approved)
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

/// The complete identifier of [`work_plan`] at `version`, a release
/// candidate, which carries no authentication (PROC 2.0.0 draft, rule D9).
pub(crate) fn definition_id(version: &str) -> String {
    format!("org.example.hospital::openEHR-PROC-WORK_PLAN.api_note.v{version}-rc.1")
}

/// A deployment of [`work_plan`] at `version` (the governance profile,
/// `DEPLOYMENT`).
pub(crate) fn deploy(version: &str) -> Value {
    json!({
        "_type": "DEPLOYMENT",
        "definition": definition_id(version),
        "data_category": {"terminology_id": "local", "code_string": "default"}
    })
}

/// The binding's refusal code a problem's `codes` member carries first.
pub(crate) fn code(body: &Value) -> &str {
    body["codes"][0]["code"].as_str().unwrap_or_default()
}

pub(crate) struct Case {
    pub(crate) stores: Stores,
    pub(crate) client: reqwest::Client,
    pub(crate) base: String,
    pub(crate) subject_id: String,
    pub(crate) namespace: String,
    pub(crate) ehr_id: String,
    pub(crate) outsider: String,
    pub(crate) admin: String,
    pub(crate) second: String,
    pub(crate) corrector: String,
    pub(crate) servers: Vec<tokio::task::JoinHandle<()>>,
    pub(crate) records: Arc<crate::access::Memory>,
    pub(crate) service: Service,
    pub(crate) log: AccessLog,
    pub(crate) _nowhere: MockServer,
    pub(crate) _token: MockServer,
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
    pub(crate) fn subject(&self) -> Value {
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

    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{BASE}{path}", self.base)
    }

    /// A `POST` asking for the representation of what it makes.
    pub(crate) async fn post(&self, path: &str, body: &Value) -> (StatusCode, Value) {
        self.post_as(path, body, "return=representation").await
    }

    /// A `POST` with `prefer` as its `Prefer`.
    pub(crate) async fn post_as(
        &self,
        path: &str,
        body: &Value,
        prefer: &str,
    ) -> (StatusCode, Value) {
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

    /// Creates an execution of `definition` for the seeded subject, its EHR
    /// named in `openehr-ehr-id`, answering the creation and the
    /// execution's uid.
    pub(crate) async fn create(&self, definition: &str, more: Value) -> (StatusCode, Value) {
        let mut body = json!({
            "definition": {"_type": "DEFINITION_ID", "value": definition},
            "subject": self.subject(),
            "time_zone": "Europe/Amsterdam"
        });
        for (name, value) in more.as_object().unwrap() {
            body[name] = value.clone();
        }
        let response = self
            .client
            .post(self.url("/work_plan_execution"))
            .header("Prefer", "return=identifier")
            .header("openehr-ehr-id", &self.ehr_id)
            .json(&body)
            .send()
            .await
            .unwrap();
        answer(response).await
    }

    /// Deploys [`work_plan`] at `version` through `POST /deployment`, as an
    /// execution of it needs (the governance profile, "Deployments"), and
    /// answers the deployment.
    pub(crate) async fn deployed(&self, version: &str) -> Value {
        let (status, deployed) = self.post("/deployment", &deploy(version)).await;
        assert_eq!(StatusCode::CREATED, status, "{deployed}");
        deployed
    }

    /// The entity tag a read of `path` answers.
    pub(crate) async fn tag(&self, path: &str) -> String {
        let response = self.client.get(self.url(path)).send().await.unwrap();
        assert_eq!(StatusCode::OK, response.status(), "{path}");
        response.headers()["etag"].to_str().unwrap().to_owned()
    }

    /// Activates the execution `execution` at the entity tag `tag`.
    pub(crate) async fn activate(&self, execution: &str, tag: &str) -> (StatusCode, Value) {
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
    pub(crate) async fn tree(&self, execution: &str) -> (StatusCode, Value) {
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

pub(crate) async fn answer(response: reqwest::Response) -> (StatusCode, Value) {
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
    let api = api_as(
        stores,
        service,
        (cdr, trust),
        log,
        (nurse, roles),
        EVERY_SCOPE,
    )
    .await;
    serve_api(api).await
}

/// Serves `api` under the binding's base on a port of its own, answering
/// its base URL and its server.
pub(crate) async fn serve_api(api: Api) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new().nest(BASE, routes().router(api));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, server)
}

/// The scopes the cases' callers hold: every permission of every family
/// the REST API serves, and the subscription area.
pub(crate) const EVERY_SCOPE: &str = "user/plan-*.cruds user/module-*.cruds user/execution-*.cruds \
     user/task-*.cruds user/evaluation-*.cruds user/admin-subscription.cruds";

/// The API [`serve_as`] serves, for `nurse` with `roles` under the SMART
/// `scope`, each access recorded in `log`.
pub(crate) async fn api_as(
    stores: &Stores,
    service: Service,
    (cdr, trust): (ItsRestCdr, Keyring),
    log: &AccessLog,
    (nurse, roles): (Person, Vec<Value>),
    scope: &str,
) -> Api {
    let recorder = Recorder::new(
        log.clone(),
        ferrotask_server::audit::step::operator(&nurse, None),
        || Some(url::Url::parse(crate::access::ORIGIN).unwrap()),
    );
    let lane = stores.lane(&stores.application);
    let cache = SettingsCache::new(stores.application.clone());
    cache.refresh().await;
    let kek = Arc::new(Kek::new("kek-a", &[0x4b; 32]).unwrap());
    let operations = crate::cds_binding_e2e::operations(stores, &lane, (&service, &kek), log);
    Api::new(
        Arc::new(Fixed(Principal {
            person: nurse,
            actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
            roles: roles
                .into_iter()
                .map(|role| serde_json::from_value(role).unwrap())
                .collect(),
            cdr: recorder.wrap(cdr),
            grant: Grant::from_claim(scope, Honoured::default(), None),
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
    )
    .with_operations(operations)
    .with_artefact_trust(trust)
    .with_subscriptions()
}

pub(crate) async fn case() -> Case {
    Box::pin(trusting(|_served| PUBLISHER.keyring())).await
}

/// A case whose caller's server loads a `published` decision module under
/// the keys `trust` gives for the bytes the CDR serves as the seed's
/// template.
pub(crate) async fn trusting(trust: impl FnOnce(&[u8]) -> Keyring) -> Case {
    Box::pin(prepared(trust, async |_stores| {})).await
}

/// A case as [`trusting`] gives, with `prepare` run on its seeded stores
/// before its servers read their settings.
pub(crate) async fn prepared(
    trust: impl FnOnce(&[u8]) -> Keyring,
    prepare: impl AsyncFnOnce(&Stores),
) -> Case {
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
    prepare(&stores).await;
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
        (adapter_at(&nowhere.uri()), Keyring::default()),
        &log,
    )
    .await;
    let (admin, first) = serve_as(
        &stores,
        service.clone(),
        (adapter(&cdr), Keyring::default()),
        &log,
        Person::new("admin-1", [Role::Administrator, Role::ClinicalApprover]),
        Vec::new(),
    )
    .await;
    let (second, other_admin) = serve_as(
        &stores,
        service.clone(),
        (adapter(&cdr), Keyring::default()),
        &log,
        Person::new("admin-2", [Role::Administrator]),
        Vec::new(),
    )
    .await;
    let (corrector, third) = serve_as(
        &stores,
        service,
        (adapter(&cdr), Keyring::default()),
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
pub(crate) async fn approve(stores: &Stores, hash: &str) {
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

/// A request of `method` to `path` on the API at `base`, with `If-Match`
/// when given, answered with its status, body and entity tag.
pub(crate) async fn call(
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
pub(crate) async fn item(case: &Case, execution: &str, item: &str) -> (String, String) {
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
