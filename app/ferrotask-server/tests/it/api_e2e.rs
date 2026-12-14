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

/// [`work_plan`] published as `id`, with the digest of its canonical form,
/// a fixture signature and an approval of the digest `approved`.
fn published(id: &str, approved: &str) -> Value {
    let mut plan = work_plan("1.0.0", "API released");
    plan["definition_id"]["value"] = id.into();
    plan["description"]["lifecycle_state"] = "published".into();
    let canonical = ferrotask_tp::canonical::artefact_bytes(&plan).unwrap();
    let digest = ferrotask_tp::canonical::DigestAlgorithm::Sha256.hex(&canonical);
    let stamp = json!({"_type": "Iso8601_date_time", "value": "2027-01-01T00:00:00Z"});
    plan["authentication"] = json!({
        "_type": "ARTEFACT_AUTHENTICATION",
        "digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": digest},
        "signatures": [{"_type": "ARTEFACT_SIGNATURE", "format": "openpgp",
            "signer": "example signer", "key_id": "0000000000000000",
            "created": stamp, "value": "fixture"}],
        "approvals": [{"_type": "ARTEFACT_APPROVAL", "approver": "example approver",
            "approved": stamp,
            "digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": approved}}]
    });
    plan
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
                 user/evaluation-*.cruds user/admin-subscription.cruds",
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
    )
    .with_operations(operations)
    .with_module_trust(trust)
    .with_subscriptions();
    let app = Router::new().nest(BASE, routes().router(api));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, server)
}

pub(crate) async fn case() -> Case {
    Box::pin(trusting(|_served| Keyring::default())).await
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
    let (status, loaded) = case.post("/definition", &plan).await;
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
        .post("/definition?dry_run=true", &json!({"_type": "WORK_PLAN"}))
        .await;
    assert_eq!(StatusCode::OK, status);
    assert_ne!(
        Some(0),
        refused["refusals"].as_array().map(Vec::len),
        "{refused}"
    );

    let plan = work_plan("1.0.0", "API note");
    let (status, loaded) = case.post("/definition", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    assert_eq!("draft", loaded["approval_state"]);
    assert_eq!(json!(["author"]), loaded["authors"]);
    let (status, again) = case.post("/definition", &plan).await;
    assert_eq!(
        (StatusCode::OK, hash.as_str()),
        (status, again["content_hash"].as_str().unwrap())
    );
    let (status, taken) = case.post("/definition", &work_plan("1.0.0", "Other")).await;
    assert_eq!(StatusCode::CONFLICT, status);
    assert_eq!("P-IDENTIFIER", code(&taken), "{taken}");

    // NOTE: PROC 2.0.0 draft, "Approval and publication": a published definition loads with its digest, a signature and an approval, and runs only under an approval of that digest.
    let released = published(
        "org.example.hospital::openEHR-PROC-WORK_PLAN.api_released.v1.0.0",
        "00",
    );
    let (status, loaded) = case.post("/definition", &released).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let (status, refused) = case
        .create(
            "org.example.hospital::openEHR-PROC-WORK_PLAN.api_released.v1.0.0",
            json!({}),
        )
        .await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");
    assert_eq!("P-NOT-APPROVED", code(&refused), "{refused}");
    let (status, read) = case
        .get(&format!("/definition/{}", definition_id("1.0.0")))
        .await;
    assert_eq!(StatusCode::OK, status);
    assert_eq!("WORK_PLAN", read["definition"]["_type"]);

    let (status, unready) = case.post("/deployment", &deploy("1.0.0")).await;
    assert_eq!(StatusCode::CONFLICT, status, "{unready}");
    approve(&case.stores, &hash).await;
    let mut undeclared = deploy("1.0.0");
    undeclared["confirming_role"] = json!("nurse");
    let (status, refused) = case.post("/deployment", &undeclared).await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{refused}");
    let mut misplaced = deploy("1.0.0");
    misplaced["language"] = json!("nl");
    let (status, refused) = case.post("/deployment", &misplaced).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!("L-DEPLOYMENT-MEMBER", code(&refused), "{refused}");
    let (status, deployed) = case.post("/deployment", &deploy("1.0.0")).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    assert_eq!(1, deployed["version"]);
    assert_eq!(NURSE, deployed["deployment"]["deployed_by"], "{deployed}");
    let history = format!("/deployment/{}/history", deployed["uid"].as_str().unwrap());
    let (status, history) = answer(case.client.get(case.url(&history)).send().await.unwrap()).await;
    assert_eq!(StatusCode::OK, status, "{history}");
    assert_eq!("REVISION_HISTORY", history["_type"], "{history}");
    assert!(
        history["items"][0]["version_id"]["value"]
            .as_str()
            .unwrap()
            .ends_with("::ferrotask::1"),
        "{history}"
    );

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
    let (_, loaded) = case.post("/definition", &plan).await;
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
    use ferrotask_cds::service::Results as _;
    use ferrotask_server::evaluation::StoreResults;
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

    let (status, explanation) = case
        .get(&format!("/evaluation/{uid}?view=explanation"))
        .await;
    assert_eq!(StatusCode::OK, status, "{explanation}");
    let text = explanation.to_string();
    assert!(!text.contains("VALUE-"), "no value is answered: {text}");
    assert!(explanation["parameters"].is_null(), "{explanation}");
    assert_eq!(
        format!("{}::ferroehr::1", case.ehr_id),
        explanation["inputs"][0]["version_uid"]["value"]
    );
    assert_eq!("present", explanation["outputs"][0]["state"]);

    let (status, record) = case.get(&format!("/decision_record/{uid}")).await;
    assert_eq!(StatusCode::OK, status, "{record}");
    assert_eq!("DECISION_RECORD", record["_type"], "{record}");
    assert_eq!(uid.to_string(), record["result"]["value"], "{record}");
    assert_eq!(case.ehr_id, record["subject"]["value"], "{record}");
    assert_eq!(
        "org.example::sepsis_screen.v1.2.0", record["module"]["value"],
        "{record}"
    );
    assert!(
        !record.to_string().contains("VALUE-"),
        "the record repeats nothing of the result: {record}"
    );

    for (read, path, refusal) in [
        ("record", format!("/decision_record/{uid}"), "B-NOT-FOUND"),
        (
            "explanation",
            format!("/evaluation/{uid}?view=explanation"),
            "R-RESULT-UNKNOWN",
        ),
    ] {
        let response = case
            .client
            .get(format!("{}{BASE}{path}", case.outsider))
            .send()
            .await
            .unwrap();
        let (status, refused) = answer(response).await;
        assert_eq!(StatusCode::NOT_FOUND, status, "{read}: {refused}");
        assert_eq!(refusal, code(&refused), "{read}");
    }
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
    let value = json!({"group": "limits", "value": value});
    let change = (Method::POST, "/change_request");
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
    let mut widened = json!({"group": "roles", "value": widened});
    let propose = (Method::POST, "/change_request");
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
    widened["value"]["operator"] = json!("ops-2");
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

    let (status, _, safe) = send(&case, &admin, (Method::GET, "/halt/safe_mode"), none, None).await;
    assert_eq!(
        StatusCode::NOT_FOUND,
        status,
        "the store is not in safe mode: {safe}"
    );
    let (status, _, _) = send(
        &case,
        &admin,
        (Method::DELETE, "/halt/safe_mode"),
        (Some("\"safe_mode::on\""), None),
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
    let (status, _, halts) = send(&case, &admin, (Method::GET, "/halt"), none, None).await;
    assert_eq!(
        (StatusCode::OK, Some(0)),
        (status, halts["held_commits"].as_array().map(Vec::len))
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

/// The `task priority` code `urgent` as a `TASK_EXECUTION.priority` holds it.
fn urgent() -> Value {
    json!({"_type": "Terminology_code", "terminology_id": "openehr", "code_string": "urgent"})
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
        .post("/definition", &work_plan("1.0.0", "API note"))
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
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"business_status": coded("in_transit")})),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{set}");
    assert_eq!("in_transit", set["business_status"]["value"]);
    let tag = case.tag(&task).await;
    let (status, set, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"priority": coded("urgent")})),
    )
    .await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "TASK_EXECUTION.priority is a Terminology_code, not a DV_CODED_TEXT: {set}"
    );
    let (status, set, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"priority": urgent()})),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{set}");
    assert_eq!("urgent", set["priority"]["code_string"]);
    assert_eq!(
        true, set["priority_pinned"],
        "a person's priority is pinned"
    );
    let tag = case.tag(&task).await;
    let (status, cleared, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"priority": null})),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{cleared}");
    assert_eq!(
        Value::Null,
        cleared["priority_pinned"],
        "a null clears the pin"
    );
    let tag = case.tag(&task).await;
    let (status, unchanged, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"priority": null})),
    )
    .await;
    assert_eq!(
        StatusCode::OK,
        status,
        "no pin to clear changes nothing: {unchanged}"
    );
    assert_eq!(cleared, unchanged, "the task is as it was");
    assert_eq!(
        tag,
        case.tag(&task).await,
        "no event, so the entity tag stays"
    );
    let (status, refused, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"priority": urgent(), "business_status": coded("in_transit")})),
    )
    .await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "one attribute: {refused}");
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
        Some(&json!({"kind": {"_type": "DV_CODED_TEXT", "value": "at1", "defining_code":
            {"_type": "CODE_PHRASE", "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "at1"}}})),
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
        .post("/definition", &work_plan("1.1.0", "API note"))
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
    let (status, replaced) = answer(
        case.client
            .post(format!("{base}{BASE}/work_plan_execution"))
            .header("Prefer", "return=representation")
            .header("If-Match", &tag)
            .header("openehr-ehr-id", &case.ehr_id)
            .json(&replacing)
            .send()
            .await
            .unwrap(),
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
        .get(&format!(
            "/work_plan_execution?ehr_id={}&fetch=1",
            case.ehr_id
        ))
        .await;
    assert_eq!(
        (StatusCode::OK, 1),
        (status, mine.as_array().unwrap().len()),
        "{mine}"
    );
    let (status, queried) = case
        .get(&format!(
            "/work_plan_execution?status=entered_in_error&ehr_id={}",
            case.ehr_id
        ))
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
    let (status, counts) = case
        .get("/work_plan_execution?status=entered_in_error&view=population")
        .await;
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
    let (status, segment) = case.get(&format!("{path}/history?segment={head}")).await;
    assert_eq!(StatusCode::OK, status, "{segment}");
    let events = segment.as_array().unwrap().len();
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
