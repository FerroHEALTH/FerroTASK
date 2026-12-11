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
//! declaration A2b needs is read (sections 10.3 and 11.3). Each case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the CDR's demographic and admin bodies are JSON on the wire"
)]

use std::sync::Arc;
use std::time::Duration;

use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::adapter::{Config, client_tls};
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_cdr::feed::{ItsRestFeed, Reader};
use ferrotask_engine::cdr::{CdrPort, EhrId, VersionUid};
use ferrotask_engine::change::FeedDomain;
use ferrotask_server::change::ChangeLane;
use ferrotask_server::declaration::{CdrDeclaration, Declaration};
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_server::watch::Watches;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::subject;
use ferrotask_testkit::containers::{Cdr, CdrOptions, cdr_with};
use ferrotask_testkit::issuer::{ISSUER, TestIssuer};
use ferrotask_testkit::seed::{Plan, Seeder};
use openehr_its::rest::client::RetryPolicy;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::settings_e2e::{admitted, offered, stores};

/// FerroTASK's service identity, and the change feed reader it is granted.
const SERVICE: &str = "ferrotask";

/// The CDR's change feed scope (FerroEHR book, `beyond-core/outbox-feed.md`),
/// which with `[authz.rbac]` on also needs the CDR's admin role, the service
/// identity's only role (`docs/architecture.md` section 11.3).
const OUTBOX: &str = "__ferroehr.outbox";

/// The service identity's adapter at `cdr`, whose token endpoint, a stub on
/// the host, hands out `issued`; the stub lives as long as the adapter is
/// used.
async fn adapter(cdr: &Cdr, issued: String) -> (ServiceCdr, MockServer) {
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
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(30))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let url = url::Url::parse(cdr.base_url()).unwrap();
    let cdr = ServiceCdr::new(&config, move || Some(url.clone()), token).unwrap();
    (cdr, server)
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn kek() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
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
        &kek(),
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
        )
        .await;
    if offered(CASE, restarted).is_none() {
        return;
    }
    let (service, _endpoint) =
        adapter(&cdr, issuer.token(SERVICE, OUTBOX, &["ADMIN"]).unwrap()).await;
    let lane = ChangeLane::with_cdr(
        stores.application.clone(),
        SettingsCache::new(stores.application.clone()),
        stores.lane(&stores.application),
        service.cdr().clone(),
        Arc::new(lookup()),
        Watches::new(Arc::new(lookup())),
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
        cdr.restart_authenticated(&issuer, &strong_client_config())
            .await,
    )
    .is_none()
    {
        return;
    }

    let (service, _endpoint) = adapter(&cdr, issuer.token(SERVICE, READ, &[]).unwrap()).await;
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

    let (unlisted, _endpoint) = adapter(&cdr, issuer.token(UNLISTED, READ, &[]).unwrap()).await;
    let refused = unlisted.cdr().ehr_of(&seeded.subject).await.unwrap_err();
    assert!(refused.assurance_refused(), "{refused:?}");
}
