// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What degrades by design against EHRbase, a CDR that speaks ITS-REST
//! 1.1.0 and serves none of the reference CDR's extensions
//! (`docs/architecture.md` sections 8.5, 9.3 and 11.3, and the CDR
//! compatibility section of `docs/deployment.md`): its change feed answers `404`, so a round stops
//! with the feed unavailable and the lane polls with AQL instead; its
//! discovery document answers `404`, so A2b stays suspended and the
//! `cdr_declaration` indicator says why; and its EHR existence check
//! answers `404`, so the erasure reconciliation reports that the CDR has
//! none and raises nothing. Each case runs under `FERROTASK_E2E_CDR=ehrbase`
//! alone, and says it skipped and returns at once otherwise or without
//! `FERROTASK_E2E=1`.

use std::time::Duration;

use ferrohealth_health::document::State;
use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::adapter::{Config, client_tls};
use ferrotask_cdr::capability::RESTRICTION_BINDS_SYSTEM;
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_cdr::feed::{ItsRestFeed, Reader as FeedReader};
use ferrotask_engine::change::FeedDomain;
use ferrotask_server::change::Stopped;
use ferrotask_server::declaration::{CdrDeclaration, Declaration, outcome};
use ferrotask_server::reconcile;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::subject;
use ferrotask_testkit::containers::{CdrKind, cdr};
use openehr_its::rest::client::RetryPolicy;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::reference_cdr_e2e::{READER, adapter, reading, seeded};
use crate::settings_e2e::{admitted, runs_against, stores};

/// An EHR id the CDR never held.
const NEVER_HELD: &str = "0b7e5c3a-9d1f-4e2b-8a6c-5f4e3d2c1b0a";

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn kek() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
}

/// Returns whether `case` runs: the containers are admitted and EHRbase is
/// the selected CDR.
fn on_ehrbase(case: &str) -> bool {
    admitted(case) && runs_against(CdrKind::Ehrbase, case)
}

#[tokio::test]
async fn without_a_change_feed_a_round_stops_with_the_feed_unavailable() {
    if !on_ehrbase("without_a_change_feed_a_round_stops_with_the_feed_unavailable") {
        return;
    }
    let cdr = cdr().await.unwrap();
    let stores = stores().await;
    let adapter = adapter(&cdr);
    let lane = reading(&stores, adapter.clone()).await;
    seeded(&cdr, 1, 2).await;
    let source = ItsRestFeed::new(adapter, FeedReader::new(READER).unwrap());
    for domain in FeedDomain::ALL {
        let round = lane.round(&source, domain).await.unwrap();
        assert_eq!(
            (0, Some(Stopped::Unavailable)),
            (round.applied, round.stopped),
            "EHRbase serves no change feed in the {domain} domain, so the tick polls instead"
        );
    }
}

#[tokio::test]
async fn without_the_declaration_a2b_stays_suspended_and_the_indicator_says_why() {
    if !on_ehrbase("without_the_declaration_a2b_stays_suspended_and_the_indicator_says_why") {
        return;
    }
    let cdr = cdr().await.unwrap();
    let token = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"access_token":"service-token","token_type":"Bearer","expires_in":300}"#,
            "application/json",
        ))
        .mount(&token)
        .await;
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(30))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let base = url::Url::parse(cdr.base_url()).unwrap();
    let service_cdr = ServiceCdr::new(
        &config,
        move || Some(base.clone()),
        ServiceToken::new(ClientCredentials::new(
            Endpoint::Token(url::Url::parse(&format!("{}/token", token.uri())).unwrap()),
            "ferrotask".to_owned(),
            "test-secret".to_owned().into(),
        ))
        .unwrap(),
    )
    .unwrap();
    let declaration = CdrDeclaration::default();
    assert_eq!(
        Declaration::Undeclared,
        declaration.refresh(&service_cdr).await,
        "EHRbase answers the discovery document 404, which declares nothing"
    );
    assert!(!declaration.binds_system_caller(), "A2b stays suspended");
    let reported = outcome(true, declaration.state());
    assert_eq!(State::Degraded, reported.state());
    let said = format!("{reported:?}");
    assert!(said.contains(RESTRICTION_BINDS_SYSTEM), "{said}");
    assert!(said.contains("A2a proposal"), "{said}");
}

#[tokio::test]
async fn without_an_existence_check_the_reconciliation_says_so_and_raises_nothing() {
    if !on_ehrbase("without_an_existence_check_the_reconciliation_says_so_and_raises_nothing") {
        return;
    }
    let cdr = cdr().await.unwrap();
    let seed = seeded(&cdr, 1, 1).await;
    let stores = stores().await;
    for ehr in [seed.ehrs[0].ehr_id.as_str(), NEVER_HELD] {
        subject::key_for(stores.application.pool(), ehr, &lookup(), &kek())
            .await
            .unwrap();
    }
    let subjects = ferrotask_store::reconcile::subjects(stores.owner.pool(), &kek())
        .await
        .unwrap();
    let tally = reconcile::check(
        &adapter(&cdr),
        &crate::access::recorder(&crate::access::memory().0),
        &stores.owner,
        &subjects,
    )
    .await
    .unwrap();
    assert!(tally.unsupported, "the CDR has no existence check");
    assert_eq!(
        (0, 0, 0),
        (tally.checked, tally.raised.len(), tally.failed),
        "no EHR is guessed deleted or unknown"
    );
    let candidates: i64 = sqlx::query_scalar("SELECT count(*) FROM erasure_candidate")
        .fetch_one(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(0, candidates);
}
