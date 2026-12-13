// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An EHR the reference CDR deleted (`docs/architecture.md` sections 8.5
//! and 9.3): the deletion's `erase` tombstone on the change feed queues one
//! journalled erasure request, and the CDR's existence check answers `exists`, `deleted` with its time and
//! audit reference, and `unknown`, which the reconciliation records as
//! candidates and nothing more; a `5xx`, a `403` or a timeout raises
//! nothing. Each case says it skipped and returns at
//! once without `FERROTASK_E2E=1`.

use ferrotask_cdr::feed::{ItsRestFeed, Reader as FeedReader};
use ferrotask_engine::change::FeedDomain;
use ferrotask_server::reconcile;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::subject;
use ferrotask_testkit::containers::{CDR_READER_ISSUER, CdrOptions, cdr_with};
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::reference_cdr_e2e::{READER, adapter, lane, seeded};
use crate::settings_e2e::{Stores, admitted, offered, stores};

/// An EHR id the CDR never held.
const NEVER_HELD: &str = "0b7e5c3a-9d1f-4e2b-8a6c-5f4e3d2c1b0a";

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn kek() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
}

/// The subject key FerroTASK holds for `ehr`.
async fn key(stores: &Stores, ehr: &str) -> Uuid {
    subject::key_for(stores.application.pool(), ehr, &lookup(), &kek())
        .await
        .unwrap()
        .key_id()
}

/// The keys of the queued erasure requests, each with a journal entry.
async fn requested(stores: &Stores) -> Vec<Uuid> {
    sqlx::query_scalar(
        "SELECT r.key_id FROM erasure_request r JOIN journal_outbox o \
         ON o.entry_hash = r.journal_entry WHERE r.origin = 'cdr_erase_event' ORDER BY r.key_id",
    )
    .fetch_all(stores.owner.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_deletion_reaches_the_feed_and_the_existence_check_tells_each_status() {
    const CASE: &str = "a_deletion_reaches_the_feed_and_the_existence_check_tells_each_status";
    if !admitted(CASE) {
        return;
    }
    let Some(cdr) = offered(CASE, cdr_with(CdrOptions { admin: true }).await) else {
        return;
    };
    if offered(
        CASE,
        cdr.grant_change_feed_to(CDR_READER_ISSUER, READER, READER)
            .await,
    )
    .is_none()
    {
        return;
    }
    let stores = stores().await;
    let seed = seeded(&cdr, 2, 1).await;
    let deleted = seed.ehrs[0].ehr_id.as_str().to_owned();
    let kept = seed.ehrs[1].ehr_id.as_str().to_owned();
    let deleted_key = key(&stores, &deleted).await;
    let kept_key = key(&stores, &kept).await;
    let never_key = key(&stores, NEVER_HELD).await;
    if offered(CASE, cdr.delete_ehr(&deleted).await).is_none() {
        return;
    }

    let adapter = adapter(&cdr);
    let lane = lane(&stores, adapter.clone());
    let source = ItsRestFeed::new(adapter.clone(), FeedReader::new(READER).unwrap());
    let round = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(None, round.stopped, "the granted feed is served");
    assert_eq!(
        vec![deleted_key],
        requested(&stores).await,
        "the tombstone queues one journalled erasure request"
    );
    let again = lane.round(&source, FeedDomain::Clinical).await.unwrap();
    assert_eq!(0, again.applied);
    assert_eq!(1, requested(&stores).await.len(), "and only one");

    let subjects = ferrotask_store::reconcile::subjects(stores.owner.pool(), &kek())
        .await
        .unwrap();
    let tally = reconcile::check(
        &adapter,
        &crate::access::recorder(&crate::access::memory().0),
        &stores.owner,
        &subjects,
    )
    .await
    .unwrap();
    assert_eq!(
        (3, 0, false),
        (tally.checked, tally.failed, tally.unsupported)
    );
    assert_eq!(
        2,
        tally.raised.len(),
        "deleted and unknown raise, exists does not"
    );
    let candidates: Vec<(Uuid, String, bool, bool)> = sqlx::query_as(
        "SELECT key_id, existence, cdr_deleted_at IS NOT NULL, cdr_audit_reference IS NOT NULL \
         FROM erasure_candidate ORDER BY existence",
    )
    .fetch_all(stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        vec![
            (deleted_key, "deleted".to_owned(), true, true),
            (never_key, "unknown".to_owned(), false, false),
        ],
        candidates,
        "the deletion carries the CDR's time and audit reference"
    );
    assert!(!candidates.iter().any(|(key, ..)| *key == kept_key));
    let erased: i64 = sqlx::query_scalar("SELECT count(*) FROM subject_key")
        .fetch_one(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        3, erased,
        "a candidate erases nothing until the privacy role confirms"
    );
}

/// An adapter at `server`, giving up after `timeout`, trying once.
fn stub_adapter(
    server: &MockServer,
    timeout: std::time::Duration,
) -> ferrotask_cdr::adapter::ItsRestCdr {
    let config = ferrotask_cdr::adapter::Config::new(
        ferrotask_cdr::adapter::client_tls(rustls::RootCertStore::empty()).unwrap(),
    )
    .with_timeout(timeout)
    .with_retry(openehr_its::rest::client::RetryPolicy {
        max_attempts: 1,
        initial_backoff: std::time::Duration::from_millis(1),
        max_backoff: std::time::Duration::from_millis(1),
    });
    let url = url::Url::parse(&format!("{}/openehr/v1", server.uri())).unwrap();
    ferrotask_cdr::adapter::ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        openehr_its::rest::client::Credentials::bearer("unchecked"),
    )
    .unwrap()
}

#[tokio::test]
async fn a_5xx_a_403_or_a_timeout_from_the_existence_check_raises_nothing() {
    if !admitted("a_5xx_a_403_or_a_timeout_from_the_existence_check_raises_nothing") {
        return;
    }
    let stores = stores().await;
    key(&stores, NEVER_HELD).await;
    let subjects = ferrotask_store::reconcile::subjects(stores.owner.pool(), &kek())
        .await
        .unwrap();
    for answer in [
        ResponseTemplate::new(503),
        ResponseTemplate::new(403),
        ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(5)),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/extensions/v1/admin/ehr-existence"))
            .respond_with(answer)
            .mount(&server)
            .await;
        let adapter = stub_adapter(&server, std::time::Duration::from_millis(500));
        let tally = reconcile::check(
            &adapter,
            &crate::access::recorder(&crate::access::memory().0),
            &stores.owner,
            &subjects,
        )
        .await
        .unwrap();
        assert_eq!(
            (0, 1),
            (tally.raised.len(), tally.failed),
            "a failed check raises nothing"
        );
    }
    let candidates: i64 = sqlx::query_scalar("SELECT count(*) FROM erasure_candidate")
        .fetch_one(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(0, candidates);
    assert!(requested(&stores).await.is_empty(), "and queues no erasure");
}
