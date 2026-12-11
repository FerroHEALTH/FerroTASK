// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Deploying an approved artefact against PostgreSQL 19: the refusals, the
//! steps run against the CDR before the version is written, and a failing
//! step that leaves no deployment. Each case says it skipped and returns at
//! once without `FERROTASK_E2E=1`.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use ferrotask_cdr::error::{CdrError, Operation};
use ferrotask_engine::cdr::{CdrPort, Query, StoredQuery, TemplateId};
use ferrotask_engine::change::watch::{WatchSpec, specs};
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_server::deploy::{DeployError, Deployer, Request, Step, Unregistered, check_watched};
use ferrotask_store::deployment::Unready;
use ferrotask_store::store::Store;
use ferrotask_testkit::cdr::{Call, FixtureCdr};
use openehr_its::rest::client::{Credentials, RetryPolicy};
use serde_json::value::RawValue;
use sqlx::AssertSqlSafe;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::settings_e2e::{Stores, admitted, stores};

const ARTEFACT: [u8; 32] = [0xaa; 32];
const TEMPLATE: [u8; 32] = [0xbb; 32];

pub(crate) async fn run(store: &Store, statement: String) {
    sqlx::raw_sql(AssertSqlSafe(statement))
        .execute(store.pool())
        .await
        .unwrap();
}

/// Uploads the artefact and approves it for `TEMPLATE` as `state`.
async fn approved(stores: &Stores, state: &str) {
    approve(stores, &ARTEFACT, &TEMPLATE, state).await;
}

/// Uploads the artefact `artefact` and approves it for the template
/// `template` as `state`.
pub(crate) async fn approve(
    stores: &Stores,
    artefact: &[u8; 32],
    template: &[u8; 32],
    state: &str,
) {
    let artefact = hex::encode(artefact);
    let template = hex::encode(template);
    run(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{artefact}', 'hex'), 'cds', 'demo', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))"
        ),
    )
    .await;
    run(
        &stores.owner,
        format!(
            "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{artefact}', 'hex'), '{state}', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{\"out\": \"score\"}}', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{template}', 'hex')])"
        ),
    )
    .await;
}

async fn deployments(store: &Store) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM deployment")
        .fetch_one(store.pool())
        .await
        .unwrap()
}

/// A step that fetches one template, recording that it ran.
struct FetchTemplate {
    ran: Arc<Mutex<Vec<&'static str>>>,
    name: &'static str,
}

impl<C: CdrPort + Sync> Step<C> for FetchTemplate {
    fn name(&self) -> &'static str {
        self.name
    }

    fn run<'a>(
        &'a self,
        cdr: &'a C,
    ) -> Pin<Box<dyn Future<Output = Result<(), C::Error>> + Send + 'a>> {
        Box::pin(async move {
            self.ran.lock().unwrap().push(self.name);
            cdr.template(&TemplateId::Adl14("t1".to_owned()))
                .await
                .map(|_| ())
        })
    }
}

fn request<'a>(settings: &'a RawValue, stored_queries: &'a [StoredQuery]) -> Request<'a> {
    Request {
        deployment: None,
        artefact_hash: ARTEFACT,
        template_hashes: vec![TEMPLATE],
        stored_queries,
        watches: &[],
        settings,
        set_by: "deployer",
    }
}

fn settings() -> Box<RawValue> {
    RawValue::from_string(r#"{"hooks":["patient-view"]}"#.to_owned()).unwrap()
}

#[tokio::test]
async fn an_unapproved_artefact_is_refused_before_any_step() {
    if !admitted("an_unapproved_artefact_is_refused_before_any_step") {
        return;
    }
    let stores = stores().await;
    approved(&stores, "draft").await;
    let ran = Arc::new(Mutex::new(Vec::new()));
    let deployer: Deployer<FixtureCdr> = Deployer::new(
        stores.application.clone(),
        stores.lane(&stores.application),
        vec![Box::new(FetchTemplate {
            ran: Arc::clone(&ran),
            name: "fetch",
        })],
    );
    let settings = settings();
    let refused = deployer
        .deploy(&FixtureCdr::default(), &request(&settings, &[]))
        .await;
    assert!(
        matches!(refused, Err(DeployError::Unready(Unready::NotApproved))),
        "{refused:?}"
    );
    assert!(ran.lock().unwrap().is_empty(), "no step ran");
    assert_eq!(0, deployments(&stores.owner).await);
}

#[tokio::test]
async fn every_step_runs_in_order_before_the_version_is_written() {
    if !admitted("every_step_runs_in_order_before_the_version_is_written") {
        return;
    }
    let stores = stores().await;
    approved(&stores, "approved").await;
    let ran = Arc::new(Mutex::new(Vec::new()));
    let steps: Vec<Box<dyn Step<FixtureCdr>>> = vec![
        Box::new(FetchTemplate {
            ran: Arc::clone(&ran),
            name: "first",
        }),
        Box::new(FetchTemplate {
            ran: Arc::clone(&ran),
            name: "second",
        }),
    ];
    let deployer = Deployer::new(
        stores.application.clone(),
        stores.lane(&stores.application),
        steps,
    );
    let cdr = FixtureCdr::default().with_template(
        TemplateId::Adl14("t1".to_owned()),
        ferrotask_engine::cdr::Template::Adl14("<template/>".to_owned()),
    );
    let settings = settings();
    let written = deployer
        .deploy(&cdr, &request(&settings, &[]))
        .await
        .unwrap();
    assert_eq!(1, written.version);
    assert_eq!(vec!["first", "second"], *ran.lock().unwrap());
    assert_eq!(1, deployments(&stores.owner).await);
}

#[tokio::test]
async fn a_failing_step_leaves_no_deployment_and_names_its_status_and_request_id() {
    if !admitted("a_failing_step_leaves_no_deployment_and_names_its_status_and_request_id") {
        return;
    }
    let stores = stores().await;
    approved(&stores, "approved").await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/definition/template/adl1.4/t1"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let base = url::Url::parse(&format!("{}/openehr/v1", server.uri())).unwrap();
    let config =
        Config::new(client_tls(rustls::RootCertStore::empty()).unwrap()).with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: std::time::Duration::from_millis(1),
            max_backoff: std::time::Duration::from_millis(1),
        });
    let cdr = ItsRestCdr::new(
        &config,
        move || Some(base.clone()),
        Credentials::bearer("t"),
    )
    .unwrap();
    let ran = Arc::new(Mutex::new(Vec::new()));
    let deployer: Deployer<ItsRestCdr> = Deployer::new(
        stores.application.clone(),
        stores.lane(&stores.application),
        vec![Box::new(FetchTemplate {
            ran: Arc::clone(&ran),
            name: "fetch",
        })],
    );
    let settings = settings();
    let failed = deployer
        .deploy(&cdr, &request(&settings, &[]))
        .await
        .unwrap_err();
    let DeployError::Step { step, source } = failed else {
        panic!("a step failure: {failed:?}");
    };
    assert_eq!("fetch", step);
    assert!(
        matches!(
            source,
            CdrError::Failed {
                operation: Operation::FetchTemplate,
                status: http::StatusCode::SERVICE_UNAVAILABLE,
                ..
            }
        ),
        "{source:?}"
    );
    let sent = server.received_requests().await.unwrap()[0]
        .headers
        .get("x-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        Some(sent.as_str()),
        source
            .request_id()
            .map(ferrotask_cdr::error::RequestId::as_str)
    );
    assert_eq!(0, deployments(&stores.owner).await, "nothing is written");
    let failing = FixtureCdr::default().failing();
    let fixture_deployer: Deployer<FixtureCdr> = Deployer::new(
        stores.application.clone(),
        stores.lane(&stores.application),
        vec![Box::new(FetchTemplate { ran, name: "fetch" })],
    );
    assert!(
        fixture_deployer
            .deploy(&failing, &request(&settings, &[]))
            .await
            .is_err()
    );
    assert_eq!(
        0,
        deployments(&stores.owner).await,
        "nor with the fixture CDR"
    );
}

/// The stored queries of the artefact, each under the name its path
/// derives.
fn stored_queries() -> Vec<StoredQuery> {
    ["/data_requirements/0", "/data_requirements/1"]
        .into_iter()
        .map(|path| {
            StoredQuery::new(
                Query::derived(&ARTEFACT, path),
                format!(
                    "SELECT e FROM EHR h[ehr_id/value = $ehr_id] CONTAINS OBSERVATION e -- {path}"
                ),
            )
        })
        .collect()
}

#[tokio::test]
async fn every_stored_query_is_registered_before_the_steps_and_the_version() {
    if !admitted("every_stored_query_is_registered_before_the_steps_and_the_version") {
        return;
    }
    let stores = stores().await;
    approved(&stores, "approved").await;
    let ran = Arc::new(Mutex::new(Vec::new()));
    let deployer: Deployer<FixtureCdr> = Deployer::new(
        stores.application.clone(),
        stores.lane(&stores.application),
        vec![Box::new(FetchTemplate {
            ran: Arc::clone(&ran),
            name: "fetch",
        })],
    );
    let cdr = FixtureCdr::default().with_template(
        TemplateId::Adl14("t1".to_owned()),
        ferrotask_engine::cdr::Template::Adl14("<template/>".to_owned()),
    );
    let queries = stored_queries();
    let settings = settings();
    deployer
        .deploy(&cdr, &request(&settings, &queries))
        .await
        .unwrap();
    let calls: Vec<_> = cdr
        .calls()
        .into_iter()
        .map(|call| match call {
            Call::RegisterQuery(query) => format!("register {}", query.query().name()),
            Call::Template(_) => "template".to_owned(),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        vec![
            format!("register {}", queries[0].query().name()),
            format!("register {}", queries[1].query().name()),
            "template".to_owned(),
        ],
        calls,
        "the queries are registered first, in order"
    );
    assert_eq!(2, cdr.registered().len());
    assert_eq!(1, deployments(&stores.owner).await);
    // A second version of the same artefact registers the same queries again.
    deployer
        .deploy(&cdr, &request(&settings, &queries))
        .await
        .unwrap();
    assert_eq!(2, cdr.registered().len());
}

#[tokio::test]
async fn a_refused_registration_leaves_no_deployment_and_names_the_query() {
    if !admitted("a_refused_registration_leaves_no_deployment_and_names_the_query") {
        return;
    }
    let stores = stores().await;
    approved(&stores, "approved").await;
    let server = MockServer::start().await;
    let queries = stored_queries();
    Mock::given(method("PUT"))
        .and(path(format!(
            "/openehr/v1/definition/query/{}/1.0.0",
            queries[0].query().name()
        )))
        .respond_with(ResponseTemplate::new(409))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/openehr/v1/definition/query/{}/1.0.0",
            queries[0].query().name()
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "name": queries[0].query().name(),
            "type": "AQL",
            "version": "1.0.0",
            "saved": "2026-12-11T09:00:00Z",
            "q": "SELECT e FROM EHR e"
        })))
        .mount(&server)
        .await;
    let base = url::Url::parse(&format!("{}/openehr/v1", server.uri())).unwrap();
    let config =
        Config::new(client_tls(rustls::RootCertStore::empty()).unwrap()).with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: std::time::Duration::from_millis(1),
            max_backoff: std::time::Duration::from_millis(1),
        });
    let cdr = ItsRestCdr::new(
        &config,
        move || Some(base.clone()),
        Credentials::bearer("t"),
    )
    .unwrap();
    let ran = Arc::new(Mutex::new(Vec::new()));
    let deployer: Deployer<ItsRestCdr> = Deployer::new(
        stores.application.clone(),
        stores.lane(&stores.application),
        vec![Box::new(FetchTemplate {
            ran: Arc::clone(&ran),
            name: "fetch",
        })],
    );
    let settings = settings();
    let failed = deployer
        .deploy(&cdr, &request(&settings, &queries))
        .await
        .unwrap_err();
    let DeployError::Register { query, source } = failed else {
        panic!("a registration failure: {failed:?}");
    };
    assert_eq!(queries[0].query(), &query);
    assert!(
        matches!(
            source,
            CdrError::Refused {
                operation: Operation::RegisterQuery,
                status: http::StatusCode::CONFLICT,
                ..
            }
        ),
        "{source:?}"
    );
    assert!(ran.lock().unwrap().is_empty(), "no step ran");
    assert_eq!(0, deployments(&stores.owner).await, "nothing is written");
}

/// The watched variable `notes` of a Task Planning artefact, whose one
/// requirement has a currency, so its re-read runs the requirement's
/// stored query.
fn watches() -> Vec<WatchSpec> {
    use ferrotask_testkit::seed::{NOTE_ARCHETYPE, NOTE_TEXT_PATH, TEMPLATE as OPT, TEMPLATE_ID};
    let context = serde_json::from_str::<Vec<_>>(&format!(
        r#"[{{"_type": "EXTERNAL_VARIABLE", "name": "notes", "type": "List<DV_TEXT>",
            "patient_derived": true, "output": "note", "refresh": "on_change",
            "populating_call": {{"_type": "QUERY_CALL", "query_name": "org.example::notes",
              "query_version": "1.0.0"}},
            "data_requirements": [{{"_type": "DATA_REQUIREMENT", "name": "notes",
              "archetype_id": "{NOTE_ARCHETYPE}", "template_id": "{TEMPLATE_ID}",
              "elements": [{{"_type": "ELEMENT_BINDING", "name": "text",
                "path": "{NOTE_TEXT_PATH}", "rm_type": "DV_TEXT"}}],
              "cardinality": "many",
              "currency": {{"_type": "Iso8601_duration", "value": "P1D"}}}}]}}]"#
    ))
    .unwrap();
    let templates = Templates::new([openehr_its::opt14::from_xml(OPT).unwrap()]).unwrap();
    specs(
        &context,
        openehr_rm::Generation::V1_2,
        &templates,
        "/context",
    )
    .unwrap()
}

// NOTE: PROC 2.0.0 draft, "Data requirements and change detection": a re-read with a currency
// runs its requirement's stored query, so a deployment that does not register it is refused.
#[test]
fn a_watched_requirement_whose_stored_query_is_not_registered_is_refused_by_name() {
    let watches = watches();
    let needed = watches[0].requirements()[0].stored_query(&ARTEFACT);
    assert_eq!(
        Err(Unregistered {
            path: "/context/0/data_requirements/0".to_owned(),
            query: needed.query().clone(),
        }),
        check_watched(&watches, &ARTEFACT, &stored_queries())
    );
    let other_text = StoredQuery::new(needed.query().clone(), "SELECT e FROM EHR h");
    assert!(
        check_watched(&watches, &ARTEFACT, &[other_text]).is_err(),
        "the query under its name with another text is no registration"
    );
    assert_eq!(Ok(()), check_watched(&watches, &ARTEFACT, &[needed]));
}

#[tokio::test]
async fn a_deployment_missing_a_watched_query_calls_nothing_and_writes_nothing() {
    if !admitted("a_deployment_missing_a_watched_query_calls_nothing_and_writes_nothing") {
        return;
    }
    let stores = stores().await;
    approved(&stores, "approved").await;
    let deployer: Deployer<FixtureCdr> = Deployer::new(
        stores.application.clone(),
        stores.lane(&stores.application),
        Vec::new(),
    );
    let cdr = FixtureCdr::default();
    let (queries, watches, settings) = (stored_queries(), watches(), settings());
    let mut refused = request(&settings, &queries);
    refused.watches = &watches;
    let error = deployer.deploy(&cdr, &refused).await.unwrap_err();
    assert!(
        matches!(&error, DeployError::Unregistered(missing) if missing.path == "/context/0/data_requirements/0"),
        "{error:?}"
    );
    assert!(cdr.calls().is_empty(), "no CDR call");
    assert_eq!(0, deployments(&stores.owner).await, "no deployment written");
}
