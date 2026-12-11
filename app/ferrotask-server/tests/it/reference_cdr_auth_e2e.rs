// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's service identity against the reference CDR with
//! authentication on (`docs/architecture.md` sections 8.5, 9.3 and 9.5).
//!
//! The CDR is seeded, and its grants and deletions are written, while its
//! authentication is off; then a server with authentication on takes over
//! the same database, trusting the testkit's issuer alone ([`TestIssuer`]).
//! FerroTASK's service identity gets its token from a token endpoint stub
//! on the host that hands out tokens of that issuer. Each case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

use std::time::Duration;

use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::adapter::{Config, client_tls};
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_cdr::feed::{ItsRestFeed, Reader};
use ferrotask_engine::change::FeedDomain;
use ferrotask_server::change::{ChangeLane, Unwatched};
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::subject;
use ferrotask_testkit::containers::{Cdr, CdrKind, CdrOptions, cdr_with};
use ferrotask_testkit::issuer::{ISSUER, TestIssuer};
use ferrotask_testkit::seed::{Plan, Seeder};
use openehr_its::rest::client::RetryPolicy;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::settings_e2e::{admitted, runs_against, stores};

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
    if !admitted(
        "under_a_restricted_default_the_service_identity_reads_the_feed_and_a_tombstone_queues_the_erasure",
    ) || !runs_against(
        CdrKind::Reference,
        "under_a_restricted_default_the_service_identity_reads_the_feed_and_a_tombstone_queues_the_erasure",
    ) {
        return;
    }
    let mut cdr = cdr_with(CdrOptions { admin: true }).await.unwrap();
    cdr.grant_change_feed_to(ISSUER, SERVICE, SERVICE)
        .await
        .unwrap();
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
    cdr.delete_ehr(erased.as_str()).await.unwrap();

    let issuer = TestIssuer::new().unwrap();
    cdr.restart_authenticated(
        &issuer,
        "[authz.rbac]\nehr_access_default = \"restricted\"\nrole_issuers = [\"e2e\"]\n",
    )
    .await
    .unwrap();
    let (service, _endpoint) =
        adapter(&cdr, issuer.token(SERVICE, OUTBOX, &["ADMIN"]).unwrap()).await;
    let lane = ChangeLane::with_cdr(
        stores.application.clone(),
        SettingsCache::new(stores.application.clone()),
        stores.lane(&stores.application),
        service.cdr().clone(),
        lookup(),
        Unwatched,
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
