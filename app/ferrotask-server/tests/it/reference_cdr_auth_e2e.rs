// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's service identity against the reference CDR with
//! authentication on (`docs/architecture.md` sections 8.5, 9.3 and 9.5).
//!
//! The CDR is seeded, and its grants and deletions are written, while its
//! authentication is off; then a server with authentication on takes over
//! the same database, trusting the testkit's issuer alone ([`TestIssuer`]).
//! FerroTASK's service identity gets its token from a token endpoint stub
//! on the host that hands out tokens of that issuer. Under an assurance
//! minimum the service identity, listed as a strong client, reads, an
//! unlisted client is refused `cdr_assurance_refused`, a restriction scoped
//! to a named professional or to a role binds the service identity, and the
//! declaration A2b needs is read (sections 10.3 and 11.3). Over mutual TLS a
//! certificate-bound token reads and an unbound one is refused, and an
//! engine commit names the service identity's `AGENT` as its committer
//! (section 9.5). Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the CDR's demographic and admin bodies are JSON on the wire"
)]

use std::sync::Arc;
use std::time::Duration;

use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::adapter::{Config, client_tls, client_tls_presenting};
use ferrotask_cdr::commit::compose::Origin;
use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_cdr::commit::point::{self, Outcome};
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_cdr::feed::{ItsRestFeed, Reader};
use ferrotask_engine::cdr::{CdrPort, EhrId, EngineAudit, VersionUid};
use ferrotask_engine::change::FeedDomain;
use ferrotask_server::api::onward::actor;
use ferrotask_server::change::ChangeLane;
use ferrotask_server::commit::{CommitLane, Ended, Intent};
use ferrotask_server::declaration::{CdrDeclaration, Declaration};
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::watch::Watches;
use ferrotask_store::subject;
use ferrotask_testkit::containers::{Cdr, CdrOptions, cdr_with};
use ferrotask_testkit::issuer::{ISSUER, TestIssuer};
use ferrotask_testkit::seed::{Plan, Seeder};
use ferrotask_testkit::tls::TlsMaterial;
use openehr_its::rest::client::RetryPolicy;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::commit_e2e::{ARTEFACT, EXECUTION, execution, intend, template_shaped};
use crate::executing::{approve_setting, kek_1, lookup};
use crate::poll_identity_e2e::granting;
use crate::settings_e2e::{Stores, admitted, offered, stores};
use crate::support::read_settings;

/// FerroTASK's service identity, and the change feed reader it is granted.
const SERVICE: &str = "ferrotask";

/// The invented person of the committer case, by the subject of their token.
const PERSON: &str = "example-nurse";

/// The CDR's change feed scope (FerroEHR book, `beyond-core/outbox-feed.md`),
/// which with `[authz.rbac]` on also needs the CDR's admin role, the service
/// identity's only role (`docs/architecture.md` section 11.3).
const OUTBOX: &str = "__ferroehr.outbox";

/// The service identity's adapter at `cdr`, whose token endpoint, a stub on
/// the host, hands out `issued`; the stub lives as long as the adapter is
/// used.
pub(crate) async fn adapter(cdr: &Cdr, issued: String) -> (ServiceCdr, MockServer) {
    adapter_over(
        cdr.base_url(),
        issued,
        client_tls(rustls::RootCertStore::empty()).unwrap(),
    )
    .await
}

/// The service identity's adapter at the CDR `base` over the client TLS
/// `tls`, as [`adapter`] makes it.
pub(crate) async fn adapter_over(
    base: &str,
    issued: String,
    tls: rustls::ClientConfig,
) -> (ServiceCdr, MockServer) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "access_token": issued, "token_type": "Bearer", "expires_in": 600 }),
        ))
        .mount(&server)
        .await;
    let token = ServiceToken::new(ClientCredentials::new(
        Endpoint::Token(url::Url::parse(&format!("{}/token", server.uri())).unwrap()),
        SERVICE.to_owned(),
        "stub".to_owned().into(),
    ))
    .unwrap();
    let config = Config::new(tls)
        .with_timeout(Duration::from_secs(30))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let url = url::Url::parse(base).unwrap();
    let cdr = ServiceCdr::new(&config, move || Some(url.clone()), token).unwrap();
    (cdr, server)
}

#[tokio::test]
async fn under_a_restricted_default_the_service_identity_reads_the_feed_and_a_tombstone_queues_the_erasure()
 {
    const CASE: &str = "under_a_restricted_default_the_service_identity_reads_the_feed_and_a_tombstone_queues_the_erasure";
    if !admitted(CASE) {
        return;
    }
    let Some(mut cdr) = offered(CASE, cdr_with(CdrOptions { admin: true }).await) else {
        return;
    };
    if offered(
        CASE,
        cdr.grant_change_feed_to(ISSUER, SERVICE, SERVICE).await,
    )
    .is_none()
    {
        return;
    }
    let seeded = Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs: 2,
            compositions_per_ehr: 1,
            concurrency: 2,
        })
        .await
        .unwrap();
    let stores = stores().await;
    let erased = &seeded.ehrs[0].ehr_id;
    let key = subject::key_for(
        stores.application.pool(),
        erased.as_str(),
        &lookup(),
        &kek_1(),
    )
    .await
    .unwrap();
    if offered(CASE, cdr.delete_ehr(erased.as_str()).await).is_none() {
        return;
    }

    let issuer = TestIssuer::new().unwrap();
    let restarted = cdr
        .restart_authenticated(
            &issuer,
            "[authz.rbac]\nehr_access_default = \"restricted\"\nrole_issuers = [\"e2e\"]\n",
            None,
        )
        .await;
    if offered(CASE, restarted).is_none() {
        return;
    }
    let (service, _endpoint) = adapter(
        &cdr,
        issuer.token(SERVICE, OUTBOX, &["ADMIN"], None).unwrap(),
    )
    .await;
    let lane = ChangeLane::with_cdr(
        stores.application.clone(),
        SettingsCache::new(stores.application.clone()),
        stores.lane(&stores.application),
        service.cdr().clone(),
        Arc::new(lookup()),
        Watches::new(Arc::new(lookup())),
        crate::access::recorder(&crate::access::memory().0),
    );
    let source = ItsRestFeed::new(service.into_cdr(), Reader::new(SERVICE).unwrap());
    let round = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(
        None, round.stopped,
        "the service identity's token reads the feed"
    );
    assert!(
        round.applied > 0,
        "the seeded commits and the tombstone arrive"
    );
    let queued: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM erasure_request WHERE key_id = $1 AND origin = 'cdr_erase_event'",
    )
    .bind(key.key_id())
    .fetch_one(stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(1, queued, "the tombstone queues the erasure");
}

/// A system client the CDR's strong-client list does not name.
const UNLISTED: &str = "ferrotask-unlisted";

/// The scope of the service identity's reads in the assurance case.
const READ: &str = "system/composition-*.r";

/// The assurance minimum and the strong-client entry of the service
/// identity (FerroEHR book, `installation/config-authz.md`,
/// `[[authz.strong_clients]]`).
fn strong_client_config() -> String {
    format!(
        r#"[authz.assurance]
minimum = "substantial"

[authz.assurance.levels]
"http://eidas.europa.eu/LoA/substantial" = "substantial"

[[authz.strong_clients]]
issuer = "{ISSUER}"
client_id = "{SERVICE}"
authentication = "private_key_jwt"
"#
    )
}

/// A coded text of `terminology`.
fn coded(terminology: &str, code: &str) -> Value {
    json!({ "_type": "DV_CODED_TEXT", "value": code,
        "defining_code": { "_type": "CODE_PHRASE",
            "terminology_id": { "_type": "TERMINOLOGY_ID", "value": terminology },
            "code_string": code } })
}

/// A restriction of the versioned object `object` that applies to `actor`.
fn restriction(object: &str, actor: &Value) -> Value {
    json!({
        "_type": "ACCESS_DIRECTIVE",
        "name": { "_type": "DV_TEXT", "value": "restriction" },
        "archetype_node_id": "at0001",
        "kind": coded("openehr_access", "restriction"),
        "effect": coded("HL7_ConsentProvisionType", "deny"),
        "emergency_override": true,
        "applies_to": [actor],
        "data": [{ "objects": [{ "_type": "OBJECT_REF", "namespace": "local",
            "type": "VERSIONED_COMPOSITION",
            "id": { "_type": "HIER_OBJECT_ID", "value": object } }] }],
    })
}

/// Creates a professional's `PERSON` in the CDR's demographic store, while
/// its authentication is off, and returns its object id.
async fn professional(cdr: &Cdr) -> String {
    let archetype = "openEHR-DEMOGRAPHIC-PERSON.person.v1";
    let person = json!({
        "_type": "PERSON",
        "archetype_node_id": archetype,
        "archetype_details": { "_type": "ARCHETYPED",
            "archetype_id": { "_type": "ARCHETYPE_ID", "value": archetype },
            "rm_version": "1.1.0" },
        "name": { "_type": "DV_TEXT", "value": "Synthetic Consultant" },
        "identities": [{ "_type": "PARTY_IDENTITY", "archetype_node_id": "at0001",
            "name": { "_type": "DV_TEXT", "value": "legal name" },
            "details": { "_type": "ITEM_TREE", "archetype_node_id": "at0002",
                "name": { "_type": "DV_TEXT", "value": "structure" },
                "items": [{ "_type": "ELEMENT", "archetype_node_id": "at0003",
                    "name": { "_type": "DV_TEXT", "value": "family" },
                    "value": { "_type": "DV_TEXT", "value": "Consultant" } }] } }]
    });
    let answer = reqwest::Client::new()
        .post(format!("{}/demographic/person", cdr.base_url()))
        .header("prefer", "return=minimal")
        .json(&person)
        .send()
        .await
        .unwrap();
    let status = answer.status();
    let etag = answer
        .headers()
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim_start_matches("W/").trim_matches('"').to_owned());
    let Some(uid) = etag else {
        panic!("{status}: {}", answer.text().await.unwrap());
    };
    uid.split("::").next().unwrap().to_owned()
}

/// Records, on the person's instruction and while the CDR's authentication
/// is off, a restriction of `named` to one professional and of `role` to one
/// role (FerroEHR book, `access-control.md`, EHDS Art. 8).
async fn restrict(cdr: &Cdr, ehr: &EhrId, named: &VersionUid, role: &VersionUid) {
    let http = reqwest::Client::new();
    let route = format!("{}/admin/ehr-access", cdr.extensions_url());
    let read: Value = http
        .get(format!("{route}?ehr_id={}", ehr.as_str()))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let preceding = read["versions"][0]["version_uid"].as_str().unwrap();
    let object = |version: &VersionUid| version.as_str().split("::").next().unwrap().to_owned();
    let to_professional = json!({ "_type": "ACCESS_ACTOR_SCOPE", "party": {
        "_type": "PARTY_REF", "namespace": "demographic", "type": "PERSON",
        "id": { "_type": "HIER_OBJECT_ID", "value": professional(cdr).await } } });
    let to_role = json!({ "_type": "ACCESS_ACTOR_SCOPE",
        "role": coded("urn:ferrotask:e2e:roles", "consultant") });
    let settings = json!({
        "_type": "ACCESS_DIRECTIVE_SETTINGS",
        "default_access": coded("openehr_access", "open"),
        "directives": [
            restriction(&object(named), &to_professional),
            restriction(&object(role), &to_role),
        ],
    });
    let answer = http
        .post(&route)
        .json(&json!({ "ehr_id": ehr.as_str(), "preceding_version_uid": preceding, "settings": settings }))
        .send()
        .await
        .unwrap();
    let status = answer.status();
    assert!(
        status.is_success(),
        "{status}: {}",
        answer.text().await.unwrap()
    );
}

#[tokio::test]
async fn the_strong_client_reads_under_the_minimum_restricted_data_stays_absent_and_a2b_is_declared()
 {
    const CASE: &str = "the_strong_client_reads_under_the_minimum_restricted_data_stays_absent_and_a2b_is_declared";
    if !admitted(CASE) {
        return;
    }
    let Some(mut cdr) = offered(CASE, cdr_with(CdrOptions { admin: true }).await) else {
        return;
    };
    for client in [SERVICE, UNLISTED] {
        if offered(CASE, cdr.grant_change_feed_to(ISSUER, client, client).await).is_none() {
            return;
        }
    }
    let seeded = Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs: 1,
            compositions_per_ehr: 3,
            concurrency: 2,
        })
        .await
        .unwrap();
    let seeded = &seeded.ehrs[0];
    let [open, named, role] = [0, 1, 2].map(|index| seeded.versions[index].clone());
    restrict(&cdr, &seeded.ehr_id, &named, &role).await;
    let issuer = TestIssuer::new().unwrap();
    if offered(
        CASE,
        cdr.restart_authenticated(&issuer, &strong_client_config(), None)
            .await,
    )
    .is_none()
    {
        return;
    }

    let (service, _endpoint) = adapter(&cdr, issuer.token(SERVICE, READ, &[], None).unwrap()).await;
    assert_eq!(
        Some(seeded.ehr_id.clone()),
        service.cdr().ehr_of(&seeded.subject).await.unwrap(),
        "the strong client reads under the minimum"
    );
    assert!(
        service
            .cdr()
            .composition(&seeded.ehr_id, &open)
            .await
            .unwrap()
            .is_some(),
        "unrestricted data is read"
    );
    for (restricted, scoped_to) in [(&named, "a named professional"), (&role, "a role")] {
        assert_eq!(
            None,
            service
                .cdr()
                .composition(&seeded.ehr_id, restricted)
                .await
                .unwrap(),
            "a restriction scoped to {scoped_to} binds the service identity"
        );
    }
    let declaration = CdrDeclaration::default();
    assert_eq!(Declaration::Declared, declaration.refresh(&service).await);
    assert!(declaration.binds_system_caller(), "A2b is enabled");

    let (unlisted, _endpoint) =
        adapter(&cdr, issuer.token(UNLISTED, READ, &[], None).unwrap()).await;
    let refused = unlisted.cdr().ehr_of(&seeded.subject).await.unwrap_err();
    assert!(refused.assurance_refused(), "{refused:?}");
}

/// The client TLS of the service identity at a CDR listening on `listener`:
/// trusting its authority and presenting its client certificate.
fn mutual_tls(listener: &TlsMaterial) -> rustls::ClientConfig {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(listener.ca().as_bytes()).unwrap())
        .unwrap();
    client_tls_presenting(
        roots,
        vec![CertificateDer::from_pem_slice(listener.client_certificate().as_bytes()).unwrap()],
        PrivateKeyDer::from_pem_slice(listener.client_key().as_bytes()).unwrap(),
    )
    .unwrap()
}

/// The assurance minimum and the strong-client entry of the service
/// identity bound to its TLS client certificate (FerroEHR book,
/// `installation/config-authz.md`, `[[authz.strong_clients]]`).
fn bound_strong_client_config() -> String {
    format!("{}certificate_bound = true\n", strong_client_config())
}

#[tokio::test]
async fn over_mutual_tls_a_certificate_bound_token_reads_under_the_minimum_and_an_unbound_one_is_refused()
 {
    const CASE: &str = "over_mutual_tls_a_certificate_bound_token_reads_under_the_minimum_and_an_unbound_one_is_refused";
    if !admitted(CASE) {
        return;
    }
    let mut cdr = cdr_with(CdrOptions::default()).await.unwrap();
    let seeded = Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs: 1,
            compositions_per_ehr: 1,
            concurrency: 1,
        })
        .await
        .unwrap();
    let seeded = &seeded.ehrs[0];
    let issuer = TestIssuer::new().unwrap();
    let Some(listener) = offered(
        CASE,
        cdr.restart_authenticated_mutual_tls(&issuer, &bound_strong_client_config())
            .await,
    ) else {
        return;
    };

    let bound = issuer
        .bound_token(SERVICE, READ, &[], listener.client_thumbprint())
        .unwrap();
    let (service, _endpoint) = adapter_over(cdr.base_url(), bound, mutual_tls(&listener)).await;
    assert_eq!(
        Some(seeded.ehr_id.clone()),
        service.cdr().ehr_of(&seeded.subject).await.unwrap(),
        "the certificate-bound token reads under the minimum over mutual TLS (RFC 8705 §3)"
    );

    let unbound = issuer.token(SERVICE, READ, &[], None).unwrap();
    let (unbound, _endpoint) = adapter_over(cdr.base_url(), unbound, mutual_tls(&listener)).await;
    let refused = unbound.cdr().ehr_of(&seeded.subject).await.unwrap_err();
    assert!(
        refused.assurance_refused(),
        "a certificate_bound client's unbound token meets no strong client: {refused:?}"
    );
}

/// The identifier issuer of the facility the service identity commits for,
/// and its identifier.
const FACILITY_ISSUER: &str = "urn:ferrotask:e2e:facility";
const FACILITY: &str = "ward-7";

/// The decision record an engine commit names.
const DECISION: &str = "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9f0d01";

/// The identifier issuer of the professional a relayed act names, and its
/// identifier.
const PROFESSIONAL_ISSUER: &str = "urn:ferrotask:e2e:professional";
const PROFESSIONAL: &str = "nurse-1";

/// Names a professional by an identifier as the composer and the facility of
/// the grant as the context's `health_care_facility`, as a relayed person's
/// act must (FerroEHR book, "Operational policy", "What a system client may
/// do").
fn relayed(mut value: Value) -> Value {
    let identifier = |issuer: &str, id: &str| json!([{ "_type": "DV_IDENTIFIER", "issuer": issuer, "assigner": issuer, "id": id, "type": "local" }]);
    value["composer"] = json!({ "_type": "PARTY_IDENTIFIED", "name": "Synthetic Nurse",
        "identifiers": identifier(PROFESSIONAL_ISSUER, PROFESSIONAL) });
    value["context"]["health_care_facility"] = json!({ "_type": "PARTY_IDENTIFIED",
        "name": "Ward 7", "identifiers": identifier(FACILITY_ISSUER, FACILITY) });
    value
}

/// Asserts that a committed composition's composer is the professional
/// [`relayed`] names, its identifier kept through the FLAT form and the CDR.
fn assert_composer_is_the_professional(composer: &Value) {
    assert_eq!(
        Some("Synthetic Nurse"),
        composer["name"].as_str(),
        "the composer is the professional: {composer}"
    );
    let identifiers = composer["identifiers"].as_array().map(Vec::as_slice);
    let [identifier] = identifiers.unwrap_or_default() else {
        panic!("the composer keeps its one identifier: {composer}");
    };
    assert_eq!(
        (Some(PROFESSIONAL_ISSUER), Some(PROFESSIONAL)),
        (identifier["issuer"].as_str(), identifier["id"].as_str()),
        "the composer's identifier survives the CDR round trip: {composer}"
    );
}

/// The commit lane over `stores` at `cdr`, as `serve` builds it, its token
/// endpoint granting the scopes the deployment page names as `issuer`; the
/// endpoint lives as long as the lane is used.
async fn commit_lane(stores: &Stores, cdr: &Cdr, issuer: TestIssuer) -> (CommitLane, MockServer) {
    approve_setting(
        stores,
        "cdr",
        &format!(r#"{{"base_url":"{}"}}"#, cdr.base_url()),
    )
    .await;
    let (authorization, identity) = granting(issuer, SERVICE).await;
    let lane = CommitLane::new(
        stores.application.clone(),
        read_settings(&stores.application).await,
        (identity, CdrDeclaration::default()),
        Arc::new(kek_1()),
        (crate::access::memory().0, stores.lane(&stores.application)),
    );
    (lane, authorization)
}

#[tokio::test]
async fn an_engine_commit_under_the_service_identity_names_its_agent_and_the_decision_record() {
    const CASE: &str =
        "an_engine_commit_under_the_service_identity_names_its_agent_and_the_decision_record";
    if !admitted(CASE) {
        return;
    }
    let mut cdr = cdr_with(CdrOptions::default()).await.unwrap();
    let seeded = Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs: 1,
            compositions_per_ehr: 0,
            concurrency: 1,
        })
        .await
        .unwrap();
    let ehr = seeded.ehrs[0].ehr_id.clone();
    let Some(agent) = offered(
        CASE,
        cdr.grant_commit_composition(ISSUER, SERVICE, FACILITY_ISSUER, FACILITY)
            .await,
    ) else {
        return;
    };
    cdr.grant_system_queries(ISSUER, SERVICE).await.unwrap();
    let (template, flat) = template_shaped(&crate::reference_cdr_e2e::adapter(&cdr), relayed).await;
    let issuer = TestIssuer::new().unwrap();
    cdr.restart_authenticated(&issuer, "", None).await.unwrap();

    let stores = crate::settings_e2e::seeded().await;
    execution(&stores).await;
    let subject = subject::key_for(stores.application.pool(), ehr.as_str(), &lookup(), &kek_1())
        .await
        .unwrap();
    let key = CommitKey::new(EXECUTION, "/definition/tasks/1", "follow-up", 0).unwrap();
    intend(
        &stores.application,
        &subject,
        &Intent {
            execution: EXECUTION,
            artefact_hash: &ARTEFACT,
            key: &key,
            origin: &Origin::Module {
                id: "follow_up".to_owned(),
                hash: ARTEFACT,
            },
            ehr: &ehr,
            template: &template,
            flat: &flat,
            audit: &EngineAudit::new(DECISION, hex::encode(ARTEFACT)),
        },
        "2026-12-11T09:30:00Z".parse().unwrap(),
    )
    .await
    .unwrap();
    let reader = issuer.token(SERVICE, READ, &[], None).unwrap();
    let (lane, _authorization) = commit_lane(&stores, &cdr, issuer).await;
    let pass = lane.tick().await.unwrap();
    let Some(Ok(Ended::Commit(Outcome::Committed { version, .. }))) =
        pass.first().map(|ended| &ended.result)
    else {
        panic!("the engine commit is written: {pass:?}");
    };

    let object = version.as_str().split("::").next().unwrap();
    let read: Value = reqwest::Client::new()
        .get(format!(
            "{}/ehr/{}/versioned_composition/{object}/version/{}",
            cdr.base_url(),
            ehr.as_str(),
            version.as_str()
        ))
        .bearer_auth(reader)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let audit = &read["commit_audit"];
    assert_eq!(
        Some(agent.as_str()),
        audit["committer"]["external_ref"]["id"]["value"].as_str(),
        "the committer refers to the service identity's AGENT: {audit}"
    );
    assert!(
        audit["description"]["value"]
            .as_str()
            .is_some_and(|text| text.contains(DECISION)),
        "the description names the decision record: {audit}"
    );
    assert_composer_is_the_professional(&read["data"]["composer"]);
}

// NOTE: FerroEHR book, "Who is the committer": a stated committer is taken only when it states nothing the CDR's own does not.
#[tokio::test]
async fn a_person_is_the_committer_by_the_issuer_and_subject_of_their_token() {
    const CASE: &str = "a_person_is_the_committer_by_the_issuer_and_subject_of_their_token";
    if !admitted(CASE) {
        return;
    }
    let mut cdr = cdr_with(CdrOptions::default()).await.unwrap();
    let seeded = Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&Plan {
            ehrs: 1,
            compositions_per_ehr: 0,
            concurrency: 1,
        })
        .await
        .unwrap();
    let ehr = seeded.ehrs[0].ehr_id.clone();
    let open = crate::reference_cdr_e2e::adapter(&cdr);
    open.register_query(&point::key_query()).await.unwrap();
    let (template, flat) = template_shaped(&open, |example| example).await;
    let issuer = TestIssuer::new().unwrap();
    if offered(CASE, cdr.restart_authenticated(&issuer, "", None).await).is_none() {
        return;
    }

    let token = issuer
        .person_token(
            PERSON,
            SERVICE,
            "user/composition-*.cr user/aql-*.rs",
            "http://eidas.europa.eu/LoA/substantial",
            &[ferrotask_testkit::issuer::AUDIENCE],
            jiff::Timestamp::now().as_second() + 600,
        )
        .unwrap();
    let (person, _endpoint) = adapter(&cdr, token).await;
    let key = CommitKey::new(EXECUTION, "/definition/tasks/1", "follow-up", 0).unwrap();
    let composition = template
        .compose(
            &flat,
            &key,
            &Origin::Task,
            "2026-12-11T09:30:00Z".parse().unwrap(),
        )
        .unwrap();
    let outcome = point::attempt(
        person.cdr(),
        point::Attempt {
            ehr: &ehr,
            key: &key,
            composition: serde_json::value::to_raw_value(&composition).unwrap(),
            committer: &actor(Some(ISSUER), PERSON),
            description: None,
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(outcome, Outcome::Committed { .. }),
        "the CDR takes the person as the committer: {outcome:?}"
    );
}
