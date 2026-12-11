// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Change events committed while the CDR cannot be reached are processed
//! once it can be again, through both the change feed and the AQL poller
//! (`docs/architecture.md` sections 9.3 and 25.8): neither position moves
//! while a read fails. Each case says it skipped and returns at once
//! without `FERROTASK_E2E=1`.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
use ferrotask_cdr::feed::{ItsRestFeed, Reader as FeedReader};
use ferrotask_engine::change::FeedDomain;
use ferrotask_store::feed;
use ferrotask_testkit::containers::{CdrKind, cdr};
use openehr_its::rest::client::{Credentials, RetryPolicy};
use url::Url;

use crate::reference_cdr_e2e::{READER, lane, seeded};
use crate::settings_e2e::{admitted, runs_against, stores};

/// An adapter whose base URL the case moves between the CDR and nowhere.
fn switchable(at: &Arc<Mutex<Option<Url>>>) -> ItsRestCdr {
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(5))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let at = Arc::clone(at);
    ItsRestCdr::new(
        &config,
        move || at.lock().unwrap_or_else(PoisonError::into_inner).clone(),
        Credentials::bearer("unchecked"),
    )
    .unwrap()
}

#[tokio::test]
async fn events_committed_during_an_outage_are_processed_after_it_by_the_feed_and_the_poller() {
    if !admitted(
        "events_committed_during_an_outage_are_processed_after_it_by_the_feed_and_the_poller",
    ) || !runs_against(
        CdrKind::Reference,
        "events_committed_during_an_outage_are_processed_after_it_by_the_feed_and_the_poller",
    ) {
        return;
    }
    let cdr = cdr().await.unwrap();
    cdr.grant_change_feed(READER).await.unwrap();
    let stores = stores().await;
    let up = Url::parse(cdr.base_url()).unwrap();
    let at = Arc::new(Mutex::new(Some(up.clone())));
    let adapter = switchable(&at);
    let lane = lane(&stores, adapter.clone());
    let source = ItsRestFeed::new(adapter, FeedReader::new(READER).unwrap());
    lane.poll().await.unwrap();
    lane.round(&source, FeedDomain::Clinical).await.unwrap();
    let before = feed::position(stores.application.pool(), FeedDomain::Clinical)
        .await
        .unwrap();
    let since = ferrotask_store::poll::since(stores.application.pool())
        .await
        .unwrap();

    // The outage: FerroTASK reaches no CDR while the CDR takes commits.
    *at.lock().unwrap() = Some(Url::parse("https://127.0.0.1:9/openehr/v1").unwrap());
    let seed = seeded(&cdr, 2, 3).await;
    assert!(lane.round(&source, FeedDomain::Clinical).await.is_err());
    assert!(lane.poll().await.is_err());
    assert_eq!(
        before.processed,
        feed::position(stores.application.pool(), FeedDomain::Clinical)
            .await
            .unwrap()
            .processed,
        "the feed position does not move past events it did not process"
    );
    assert_eq!(
        since,
        ferrotask_store::poll::since(stores.application.pool())
            .await
            .unwrap(),
        "the poll watermark does not move past events it did not process"
    );

    *at.lock().unwrap() = Some(up);
    let round = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(
        seed.compositions() + seed.ehrs.len(),
        round.applied,
        "the feed processes every event of the outage"
    );
    let polled = lane.poll().await.unwrap();
    assert_eq!(
        seed.compositions(),
        polled.applied,
        "the poller processes every commit of the outage"
    );
}
