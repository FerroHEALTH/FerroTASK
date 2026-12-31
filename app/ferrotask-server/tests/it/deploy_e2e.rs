// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Deploying an approved artefact against PostgreSQL 19: the refusals, the
//! stored queries registered with the CDR before the version is written,
//! and a failed registration that leaves no deployment. Each case says it skipped and returns at
//! once without `FERROTASK_E2E=1`.

use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use ferrotask_cdr::commit::point::{Reads, key_query};
use ferrotask_cdr::error::{CdrError, Operation};
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::cdr::{CdrPort as _, Query, StoredQuery};
use ferrotask_engine::change::poll;
use ferrotask_engine::change::watch::{WatchSpec, specs};
use ferrotask_engine::governance::Deployment;
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_engine::retrieve::versions::unfinished_query;
use ferrotask_server::deploy::{DeployError, Deployer, Request, Unregistered, check_watched};
use ferrotask_server::hooks::catalog::StoreCatalog;
use ferrotask_server::registration;
use ferrotask_store::deployment::Unready;
use ferrotask_store::store::Store;
use ferrotask_testkit::cdr::{Call, FixtureCdr};
use openehr_its::rest::client::{Credentials, RetryPolicy};
use sqlx::AssertSqlSafe;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::settings_e2e::{Stores, admitted, stores};

/// The content hash of the canonical bytes `{}`: their SHA-256, the hash
/// an artefact seeded with them is stored under.
pub(crate) const EMPTY_OBJECT: [u8; 32] = [
    0x44, 0x13, 0x6f, 0xa3, 0x55, 0xb3, 0x67, 0x8a, 0x11, 0x46, 0xad, 0x16, 0xf7, 0xe8, 0x64, 0x9e,
    0x94, 0xfb, 0x4f, 0xc2, 0x1f, 0xe7, 0x7e, 0x83, 0x10, 0xc0, 0x60, 0xf6, 0x1c, 0xaa, 0xff, 0x8a,
];

const ARTEFACT: [u8; 32] = EMPTY_OBJECT;
const TEMPLATE: [u8; 32] = [0xbb; 32];

pub(crate) async fn run_sql(store: &Store, statement: String) {
    sqlx::raw_sql(AssertSqlSafe(statement))
        .execute(store.pool())
        .await
        .unwrap();
}

/// Uploads the artefact and approves it for `TEMPLATE` as `state`.
async fn approved(stores: &Stores, state: &str) {
    approve(stores, b"{}", &TEMPLATE, state).await;
}

/// The content hash of `canonical` bytes: their SHA-256, as an upload
/// computes it.
pub(crate) fn content_hash(canonical: &[u8]) -> [u8; 32] {
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, canonical)
        .as_ref()
        .try_into()
        .unwrap()
}

/// Uploads an artefact of `canonical` bytes under their content hash and
/// approves it for the template `template` as `state`.
pub(crate) async fn approve(stores: &Stores, canonical: &[u8], template: &[u8; 32], state: &str) {
    let artefact = hex::encode(content_hash(canonical));
    let (canonical, template) = (hex::encode(canonical), hex::encode(template));
    run_sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode('{artefact}', 'hex'), 'cds', 'demo', '1.0.0', decode('{canonical}', 'hex'), ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))"
        ),
    )
    .await;
    run_sql(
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

fn request<'a>(settings: &'a Deployment, stored_queries: &'a [StoredQuery]) -> Request<'a> {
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

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn settings() -> Deployment {
    crate::hooks_e2e::deployment("org.example::deployed.v1.0.0", &serde_json::json!({}))
}

#[tokio::test]
async fn an_unapproved_artefact_is_refused_before_any_cdr_call() {
    if !admitted("an_unapproved_artefact_is_refused_before_any_cdr_call") {
        return;
    }
    let stores = stores().await;
    approved(&stores, "draft").await;
    let deployer = Deployer::new(stores.application.clone(), stores.lane(&stores.application));
    let (cdr, queries, settings) = (FixtureCdr::default(), stored_queries(), settings());
    let refused = deployer.deploy(&cdr, &request(&settings, &queries)).await;
    assert!(
        matches!(refused, Err(DeployError::Unready(Unready::NotApproved))),
        "{refused:?}"
    );
    assert!(cdr.calls().is_empty(), "no CDR call");
    assert_eq!(0, deployments(&stores.owner).await);
}

#[tokio::test]
async fn a_failed_registration_leaves_no_deployment_and_names_its_status_and_request_id() {
    if !admitted("a_failed_registration_leaves_no_deployment_and_names_its_status_and_request_id") {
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
    let deployer = Deployer::new(stores.application.clone(), stores.lane(&stores.application));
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
            CdrError::Failed {
                operation: Operation::RegisterQuery,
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
    assert!(
        deployer
            .deploy(&failing, &request(&settings, &queries))
            .await
            .is_err()
    );
    assert_eq!(
        0,
        deployments(&stores.owner).await,
        "nor with the fixture CDR"
    );
}

/// The stored queries of the artefact, each under the hash of its text.
fn stored_queries() -> Vec<StoredQuery> {
    ["/data_requirements/0", "/data_requirements/1"]
        .into_iter()
        .map(|path| {
            StoredQuery::named(format!(
                "SELECT e FROM EHR h[ehr_id/value = $ehr_id] CONTAINS OBSERVATION e -- {path}"
            ))
        })
        .collect()
}

#[tokio::test]
async fn every_stored_query_is_registered_before_the_version() {
    if !admitted("every_stored_query_is_registered_before_the_version") {
        return;
    }
    let stores = stores().await;
    approved(&stores, "approved").await;
    let deployer = Deployer::new(stores.application.clone(), stores.lane(&stores.application));
    let cdr = FixtureCdr::default();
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
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        vec![
            format!("register {}", queries[0].query().name()),
            format!("register {}", queries[1].query().name()),
            format!("register {}", unfinished_query().query().name()),
            format!("register {}", key_query(Reads::Latest).query().name()),
        ],
        calls,
        "the queries are registered first, in order"
    );
    assert_eq!(3, cdr.registered().len());
    assert_eq!(1, deployments(&stores.owner).await);
    // A second version of the same artefact registers the same queries again.
    deployer
        .deploy(&cdr, &request(&settings, &queries))
        .await
        .unwrap();
    assert_eq!(3, cdr.registered().len());
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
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
    let deployer = Deployer::new(stores.application.clone(), stores.lane(&stores.application));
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
    let second = format!(
        "/openehr/v1/definition/query/{}/1.0.0",
        queries[1].query().name()
    );
    assert!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .all(|request| request.url.path() != second),
        "nothing after the refused registration reaches the CDR"
    );
    assert_eq!(0, deployments(&stores.owner).await, "nothing is written");
}

/// The watched variable `notes` of a Task Planning artefact, whose one
/// requirement has a currency, so its re-read runs the requirement's
/// stored query.
fn watches() -> Vec<WatchSpec> {
    use ferrotask_testkit::seed::{NOTE_ARCHETYPE, NOTE_TEXT_PATH, TEMPLATE_ID};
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
    let templates =
        Templates::new([openehr_its::opt14::from_xml(ferrotask_testkit::seed::TEMPLATE).unwrap()])
            .unwrap();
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
    let needed = watches[0].requirements()[0].stored_query();
    assert_eq!(
        Err(Unregistered {
            path: "/context/0/data_requirements/0".to_owned(),
            query: needed.query().clone(),
        }),
        check_watched(&watches, &stored_queries())
    );
    let other_text = StoredQuery::new(needed.query().clone(), "SELECT e FROM EHR h");
    assert!(
        check_watched(&watches, &[other_text]).is_err(),
        "the query under its name with another text is no registration"
    );
    assert_eq!(Ok(()), check_watched(&watches, &[needed]));
}

#[tokio::test]
async fn a_deployment_missing_a_watched_query_calls_nothing_and_writes_nothing() {
    if !admitted("a_deployment_missing_a_watched_query_calls_nothing_and_writes_nothing") {
        return;
    }
    let stores = stores().await;
    approved(&stores, "approved").await;
    let deployer = Deployer::new(stores.application.clone(), stores.lane(&stores.application));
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

// NOTE: ITS-REST 1.1.0, definition_query_version_store: a stored version is never replaced, so a changed text under an old name is refused; docs/architecture.md section 9.2 names each query by its text.
#[tokio::test]
async fn a_start_registers_the_queries_on_a_cdr_that_holds_those_of_an_earlier_version() {
    if !admitted("a_start_registers_the_queries_on_a_cdr_that_holds_those_of_an_earlier_version") {
        return;
    }
    let stores = stores().await;
    let cdr = FixtureCdr::default();
    let old = Query::new("eu.ferrotask::changes_since", "1.0.0");
    let held = StoredQuery::new(old.clone(), "SELECT v FROM EHR e CONTAINS VERSION v");
    cdr.register_query(&held).await.unwrap();
    assert!(
        cdr.register_query(&StoredQuery::new(old.clone(), poll::stored().aql()))
            .await
            .is_err(),
        "the old name takes no new text"
    );
    let catalog = StoreCatalog::new(stores.application.clone(), Keyring::default());
    let deployed = registration::deployed(&stores.application, &catalog)
        .await
        .unwrap();
    for query in deployed.iter().chain([&poll::stored(), &poll::committed()]) {
        cdr.register_query(query).await.unwrap();
        cdr.register_query(query).await.unwrap();
    }
    let registered = cdr.registered();
    assert_eq!(
        Some("SELECT v FROM EHR e CONTAINS VERSION v"),
        registered.get(&old).map(String::as_str),
        "the earlier version's query stays as it is"
    );
    assert_eq!(
        Some(unfinished_query().aql()),
        registered
            .get(unfinished_query().query())
            .map(String::as_str)
    );
}
