// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's own position on the CDR's change feed (`docs/architecture.md`
//! sections 8.1, 8.5 and 9.3): a page moves the position with its effects in
//! one transaction, a refused sink moves nothing, an acknowledgement never
//! passes the processed position, and an `erase` event becomes a journalled
//! erasure request, or a pending row during a sink outage, which the reader
//! moves past. In safe mode the reader takes only the `erase` events,
//! journalled once the journal replay is complete, and moves no position;
//! after it nothing is acknowledged below the floor read above the CDR's
//! cursor. The AQL poll keeps its own commit instant, and the templates
//! it reads are those the current deployments compiled against.

use std::sync::Mutex;

use ferrotask_engine::cdr::{ContributionUid, EhrId};
use ferrotask_engine::change::{ChangeEvent, ChangedVersion, EventKind, FeedDomain};
use ferrotask_store::feed::{self, ChangeSink, Erasures, FeedError, Position};
use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::journal::{SinkHead, SinkView};
use ferrotask_store::poll;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::subject;
use sqlx::PgConnection;

use crate::journal_sink::{UNREAD, application};
use crate::support::{admitted, application_store, login_as, migrated, reconnect, run};

const EHR: &str = "8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b";

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn kek() -> Kek {
    Kek::new("kek-1", &[0x4b; 32]).unwrap()
}

fn erasures(lookup: &LookupKeys, writable: bool) -> Erasures<'_> {
    Erasures {
        signer: application(),
        view: SinkView {
            highest: UNREAD.highest,
            writable,
        },
        lookup,
    }
}

fn commit(seq: u64) -> ChangeEvent {
    ChangeEvent {
        domain: FeedDomain::Clinical,
        seq: Some(seq),
        kind: EventKind::Commit,
        ehr_id: Some(EhrId::new(EHR)),
        contribution: Some(ContributionUid::new("0196f1f4-8c3a-7d2e-9b1a-3c5d7e9f1a2b")),
        committed_at: Some("2026-11-02T09:15:00Z".to_owned()),
        versions: vec![ChangedVersion {
            vo_id: Some("0196f1f4-8c3b-7a10-8f2e-4d6c8b0a2e4f".to_owned()),
            kind: "COMPOSITION".to_owned(),
            template_id: Some("vital_signs.v1".to_owned()),
            change_type: "251".to_owned(),
        }],
    }
}

fn erase(seq: u64) -> ChangeEvent {
    ChangeEvent {
        domain: FeedDomain::Clinical,
        seq: Some(seq),
        kind: EventKind::Erase,
        ehr_id: Some(EhrId::new(EHR)),
        contribution: None,
        committed_at: None,
        // NOTE: the shape the reference CDR writes for an EHR's tombstone (FerroEHR `service/admin/delete.rs`).
        versions: vec![ChangedVersion {
            vo_id: None,
            kind: "EHR".to_owned(),
            template_id: None,
            change_type: "erase".to_owned(),
        }],
    }
}

/// A sink that records the seqs it was handed and each call's run of
/// them, or refuses every event.
#[derive(Default)]
struct Recording {
    seqs: Mutex<Vec<u64>>,
    runs: Mutex<Vec<Vec<u64>>>,
    refuse: bool,
}

impl ChangeSink for Recording {
    fn apply(
        &self,
        _tx: &mut PgConnection,
        events: &[ChangeEvent],
    ) -> impl Future<Output = Result<(), FeedError>> + Send {
        let result = if self.refuse {
            Err(FeedError::Sink("refused for the test".into()))
        } else {
            let run: Vec<u64> = events.iter().map(|event| event.seq.unwrap_or(0)).collect();
            self.seqs.lock().unwrap().extend(&run);
            self.runs.lock().unwrap().push(run);
            Ok(())
        };
        std::future::ready(result)
    }
}

#[tokio::test]
async fn a_page_moves_the_position_with_its_effects_and_an_acknowledgement_never_passes_it() {
    if !admitted(
        "a_page_moves_the_position_with_its_effects_and_an_acknowledgement_never_passes_it",
    ) {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let pool = store.pool();
    let lookup = lookup();
    assert_eq!(
        feed::position(pool, FeedDomain::Clinical).await.unwrap(),
        Position::default()
    );
    let sink = Recording::default();
    let moved = feed::apply(
        pool,
        FeedDomain::Clinical,
        &[commit(41), commit(42)],
        &sink,
        erasures(&lookup, true),
    )
    .await
    .unwrap();
    assert_eq!(moved.processed, Some(42));
    assert_eq!(*sink.seqs.lock().unwrap(), vec![41, 42]);
    assert!(matches!(
        feed::acknowledged(pool, FeedDomain::Clinical, 43).await,
        Err(FeedError::AboveProcessed)
    ));
    feed::acknowledged(pool, FeedDomain::Clinical, 42)
        .await
        .unwrap();
    assert_eq!(
        feed::position(pool, FeedDomain::Clinical).await.unwrap(),
        Position {
            processed: Some(42),
            acknowledged: Some(42),
            ..Position::default()
        }
    );
    assert!(matches!(
        feed::apply(
            pool,
            FeedDomain::Clinical,
            &[commit(42)],
            &sink,
            erasures(&lookup, true)
        )
        .await,
        Err(FeedError::OutOfOrder)
    ));
    let party = feed::apply(
        pool,
        FeedDomain::Party,
        &[ChangeEvent {
            domain: FeedDomain::Party,
            ehr_id: None,
            ..commit(7)
        }],
        &sink,
        erasures(&lookup, true),
    )
    .await
    .unwrap();
    assert_eq!(
        party.processed,
        Some(7),
        "a party event is taken without action"
    );
    assert_eq!(
        sink.seqs.lock().unwrap().len(),
        2,
        "the sink saw no party event"
    );
}

#[tokio::test]
async fn a_refused_sink_moves_nothing() {
    if !admitted("a_refused_sink_moves_nothing") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let lookup = lookup();
    let sink = Recording {
        refuse: true,
        ..Recording::default()
    };
    assert!(
        feed::apply(
            store.pool(),
            FeedDomain::Clinical,
            &[commit(1)],
            &sink,
            erasures(&lookup, true)
        )
        .await
        .is_err()
    );
    assert_eq!(
        feed::position(store.pool(), FeedDomain::Clinical)
            .await
            .unwrap(),
        Position::default()
    );
}

#[tokio::test]
async fn an_erase_event_becomes_a_journalled_erasure_request() {
    if !admitted("an_erase_event_becomes_a_journalled_erasure_request") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    let pool = store.pool();
    let lookup = lookup();
    let key = subject::key_for(pool, EHR, &lookup, &kek()).await.unwrap();
    feed::apply(
        pool,
        FeedDomain::Clinical,
        &[erase(5)],
        &Recording::default(),
        erasures(&lookup, true),
    )
    .await
    .unwrap();
    let requests: Vec<(uuid::Uuid, String)> =
        sqlx::query_as("SELECT key_id, origin FROM erasure_request")
            .fetch_all(owner.pool())
            .await
            .unwrap();
    assert_eq!(requests, vec![(key.key_id(), "cdr_erase_event".to_owned())]);
    let entries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM erasure_request r JOIN journal_outbox o ON o.entry_hash = r.journal_entry \
         WHERE o.signing_role = 'application' AND convert_from(o.entry, 'UTF8') LIKE '%erasure_request_event%'",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(entries, 1, "the request is journalled");
}

#[tokio::test]
async fn an_erase_event_during_a_sink_outage_does_not_stall_the_feed_reader() {
    if !admitted("an_erase_event_during_a_sink_outage_does_not_stall_the_feed_reader") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    let pool = store.pool();
    let lookup = lookup();
    let key = subject::key_for(pool, EHR, &lookup, &kek()).await.unwrap();
    let sink = Recording::default();
    let moved = feed::apply(
        pool,
        FeedDomain::Clinical,
        &[erase(5), commit(6)],
        &sink,
        erasures(&lookup, false),
    )
    .await
    .unwrap();
    assert_eq!(
        moved.processed,
        Some(6),
        "the reader moves past the erase event"
    );
    assert_eq!(
        *sink.seqs.lock().unwrap(),
        vec![6],
        "the later clinical event is not held behind it"
    );
    let pending: Vec<(i64, uuid::Uuid)> =
        sqlx::query_as("SELECT feed_seq, key_id FROM erase_event_pending")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(pending, vec![(5, key.key_id())]);
    let journalled = feed::journal_pending(pool, erasures(&lookup, true))
        .await
        .unwrap();
    assert_eq!(journalled, 1);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM erase_event_pending")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "the pending row goes with its journal entry");
    let origins: Vec<String> = sqlx::query_scalar("SELECT origin FROM erasure_request")
        .fetch_all(owner.pool())
        .await
        .unwrap();
    assert_eq!(origins, vec!["cdr_erase_event".to_owned()]);
}

#[tokio::test]
async fn each_run_of_commits_between_erase_events_reaches_the_sink_in_one_call() {
    if !admitted("each_run_of_commits_between_erase_events_reaches_the_sink_in_one_call") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let lookup = lookup();
    let sink = Recording::default();
    let moved = feed::apply(
        store.pool(),
        FeedDomain::Clinical,
        &[commit(1), commit(2), erase(3), commit(4)],
        &sink,
        erasures(&lookup, true),
    )
    .await
    .unwrap();
    assert_eq!(moved.processed, Some(4));
    assert_eq!(
        *sink.runs.lock().unwrap(),
        vec![vec![1, 2], vec![4]],
        "the erase event splits the page's commits into two runs, in page order"
    );
}

#[tokio::test]
async fn an_erase_event_for_an_ehr_with_no_key_queues_nothing() {
    if !admitted("an_erase_event_for_an_ehr_with_no_key_queues_nothing") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    let lookup = lookup();
    feed::apply(
        store.pool(),
        FeedDomain::Clinical,
        &[erase(9)],
        &Recording::default(),
        erasures(&lookup, true),
    )
    .await
    .unwrap();
    let requests: i64 = sqlx::query_scalar("SELECT count(*) FROM erasure_request")
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert_eq!(requests, 0);
}

#[tokio::test]
async fn the_poll_position_starts_at_the_database_clock_and_moves_only_forward() {
    if !admitted("the_poll_position_starts_at_the_database_clock_and_moves_only_forward") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let pool = store.pool();
    let first = poll::since(pool).await.unwrap();
    assert_eq!(
        poll::since(pool).await.unwrap(),
        first,
        "the first poll's instant is kept"
    );
    let sink = Recording::default();
    let later = first + jiff::SignedDuration::from_secs(60);
    let moved = poll::apply(
        pool,
        &[ChangeEvent {
            seq: None,
            ..commit(1)
        }],
        Some(later),
        &sink,
    )
    .await
    .unwrap();
    assert_eq!(moved, later);
    let earlier = first - jiff::SignedDuration::from_secs(60);
    assert_eq!(
        poll::apply(pool, &[], Some(earlier), &sink).await.unwrap(),
        later,
        "an older page never moves the position back"
    );
    poll::rewind(pool, earlier).await.unwrap();
    assert_eq!(
        poll::since(pool).await.unwrap(),
        earlier,
        "a reconciliation rewinds it"
    );
    poll::rewind(pool, later).await.unwrap();
    assert_eq!(
        poll::since(pool).await.unwrap(),
        earlier,
        "a rewind never moves it forward"
    );
}

#[tokio::test]
async fn a_refused_poll_page_moves_nothing() {
    if !admitted("a_refused_poll_page_moves_nothing") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let pool = store.pool();
    let first = poll::since(pool).await.unwrap();
    let sink = Recording {
        refuse: true,
        ..Recording::default()
    };
    let later = first + jiff::SignedDuration::from_secs(60);
    assert!(
        poll::apply(pool, &[commit(1)], Some(later), &sink)
            .await
            .is_err()
    );
    assert_eq!(poll::since(pool).await.unwrap(), first);
}

#[tokio::test]
async fn the_watched_templates_are_those_the_current_deployments_compiled_against() {
    if !admitted("the_watched_templates_are_those_the_current_deployments_compiled_against") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    assert!(
        poll::watched_templates(store.pool())
            .await
            .unwrap()
            .is_empty()
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'tp', 'plan', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')), \
                (sha256('\\x7b7e'::bytea), 'tp', 'other', '1.0.0', '\\x7b7e', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
         INSERT INTO template (content_hash, template_id, content) VALUES \
           (decode(repeat('b1', 32), 'hex'), 'vital_signs.v1', '\\x00'), \
           (decode(repeat('b2', 32), 'hex'), 'lab.v2', '\\x00'); \
         INSERT INTO compiled_program (artefact_hash, template_hashes, engine_version, program) VALUES \
           (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), ARRAY[decode(repeat('b1', 32), 'hex')], 'e', '\\x00'), \
           (sha256('\\x7b7e'::bytea), ARRAY[decode(repeat('b2', 32), 'hex')], 'e', '\\x00'); \
         INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) VALUES \
           ('00000000-0000-4000-8000-000000000001', 1, sha256('\\x7b7e'::bytea), '{}', 'admin', decode(repeat('ee', 32), 'hex')), \
           ('00000000-0000-4000-8000-000000000001', 2, decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), '{}', 'admin', decode(repeat('ee', 32), 'hex'))"
            .to_owned(),
    ))
    .execute(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        poll::watched_templates(store.pool()).await.unwrap(),
        ["vital_signs.v1".to_owned()].into(),
        "only the latest version of each deployment counts"
    );
}

#[tokio::test]
async fn a_pruned_gap_moves_the_feed_position_past_it_and_names_when_it_last_moved() {
    if !admitted("a_pruned_gap_moves_the_feed_position_past_it_and_names_when_it_last_moved") {
        return;
    }
    let (_postgres, _owner, store) = application_store().await;
    let pool = store.pool();
    let lookup = lookup();
    assert_eq!(
        feed::skip_pruned(pool, FeedDomain::Clinical, Some(100))
            .await
            .unwrap(),
        None
    );
    feed::apply(
        pool,
        FeedDomain::Clinical,
        &[commit(5)],
        &Recording::default(),
        erasures(&lookup, true),
    )
    .await
    .unwrap();
    let moved = feed::skip_pruned(pool, FeedDomain::Clinical, Some(100))
        .await
        .unwrap();
    assert!(
        moved.is_some(),
        "the reconciliation reads from when the position last moved"
    );
    assert_eq!(
        feed::position(pool, FeedDomain::Clinical)
            .await
            .unwrap()
            .processed,
        Some(99)
    );
}

async fn count(store: &ferrotask_store::store::Store, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn in_safe_mode_before_the_replay_the_reader_pends_erasures_and_moves_no_position() {
    if !admitted("in_safe_mode_before_the_replay_the_reader_pends_erasures_and_moves_no_position") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    let pool = store.pool();
    let lookup = lookup();
    let key = subject::key_for(pool, EHR, &lookup, &kek()).await.unwrap();
    let sink = Recording::default();
    feed::apply(
        pool,
        FeedDomain::Clinical,
        &[commit(40)],
        &sink,
        erasures(&lookup, true),
    )
    .await
    .unwrap();
    // The sink holds entries the restored store lacks: a replay window.
    let behind = SinkHead {
        seq: 5,
        entry_hash: [0x11; 32],
    };
    enter_safe_mode(pool, application(), Some(behind))
        .await
        .unwrap();

    let scanned = feed::apply(
        pool,
        FeedDomain::Clinical,
        &[commit(41), erase(42), commit(43)],
        &sink,
        erasures(&lookup, true),
    )
    .await
    .unwrap();
    assert_eq!(Some(40), scanned.processed, "safe mode moves no position");
    assert_eq!(Some(43), scanned.scanned);
    assert!(scanned.floor_pending, "the floor is read after a safe mode");
    assert_eq!(Some(43), scanned.read_after(true), "the scan reads on");
    assert_eq!(Some(40), scanned.read_after(false));
    assert_eq!(
        *sink.seqs.lock().unwrap(),
        vec![40],
        "no commit of the lost window is applied in safe mode"
    );
    let pending: Vec<(i64, uuid::Uuid)> =
        sqlx::query_as("SELECT feed_seq, key_id FROM erase_event_pending")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(pending, vec![(42, key.key_id())], "the erase event waits");
    assert_eq!(0, count(&owner, "erasure_request").await);
    assert_eq!(
        0,
        feed::journal_pending(pool, erasures(&lookup, true))
            .await
            .unwrap(),
        "before the journal replay nothing is journalled"
    );
    assert!(
        matches!(
            feed::acknowledged(pool, FeedDomain::Clinical, 40).await,
            Err(FeedError::AboveProcessed)
        ),
        "nothing is acknowledged while the floor is to be read"
    );
}

#[tokio::test]
async fn in_safe_mode_after_the_replay_an_erase_event_is_journalled_and_the_floor_holds() {
    if !admitted("in_safe_mode_after_the_replay_an_erase_event_is_journalled_and_the_floor_holds") {
        return;
    }
    let (_postgres, owner, store) = application_store().await;
    let pool = store.pool();
    let lookup = lookup();
    let key = subject::key_for(pool, EHR, &lookup, &kek()).await.unwrap();
    let sink = Recording::default();
    enter_safe_mode(pool, application(), None).await.unwrap();
    feed::apply(
        pool,
        FeedDomain::Clinical,
        &[erase(7), commit(8)],
        &sink,
        erasures(&lookup, true),
    )
    .await
    .unwrap();
    let requests: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT key_id FROM erasure_request")
        .fetch_all(owner.pool())
        .await
        .unwrap();
    assert_eq!(
        requests,
        vec![key.key_id()],
        "the replayed journal takes the feed's erase event"
    );
    assert!(sink.seqs.lock().unwrap().is_empty());

    // The CDR's cursor stood at 9: a read after it serves 10 first.
    assert!(
        feed::record_floor(pool, FeedDomain::Clinical, 10)
            .await
            .unwrap()
    );
    assert!(
        !feed::record_floor(pool, FeedDomain::Clinical, 11)
            .await
            .unwrap(),
        "the floor is read once"
    );
    // The privacy role's erasure replay shreds the key before the lift.
    run(
        &owner,
        "DELETE FROM subject_key; \
         INSERT INTO safe_mode (state, journal_seq, journal_entry, lifted_by, lifted_at) \
         VALUES ('lifted', 99, decode(repeat('a2', 32), 'hex'), 'admin', clock_timestamp())",
    )
    .await
    .unwrap();

    // After the lift the reader reads the lost window again from the
    // restored position; the erasure already requested is not requested again.
    let applied = feed::apply(
        pool,
        FeedDomain::Clinical,
        &[erase(7), commit(8), commit(10)],
        &sink,
        erasures(&lookup, true),
    )
    .await
    .unwrap();
    assert_eq!(Some(10), applied.processed);
    assert_eq!(None, applied.scanned);
    assert_eq!(
        1,
        count(&owner, "erasure_request").await,
        "an erased subject is not requested again"
    );
    assert_eq!(*sink.seqs.lock().unwrap(), vec![8, 10]);
    assert!(
        !applied.acknowledges(8),
        "below the floor, under the CDR's cursor"
    );
    assert!(matches!(
        feed::acknowledged(pool, FeedDomain::Clinical, 8).await,
        Err(FeedError::AboveProcessed)
    ));
    assert!(applied.acknowledges(10));
    feed::acknowledged(pool, FeedDomain::Clinical, 10)
        .await
        .unwrap();
    assert_eq!(
        None,
        feed::position(pool, FeedDomain::Clinical)
            .await
            .unwrap()
            .ack_floor,
        "a floor reached is cleared"
    );
}

// NOTE: docs/architecture.md section 25.6: every replica's AQL poll shares the deployment's
// poll_in_flight slots, and a bound lowered at run time applies to the next query.
#[tokio::test]
async fn the_poll_never_holds_more_query_slots_than_its_bound() {
    if !admitted("the_poll_never_holds_more_query_slots_than_its_bound") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let one = login_as(&postgres, &owner, "ferrotask_application").await;
    let other = reconnect(&postgres, "ferrotask_application").await;
    let third = reconnect(&postgres, "ferrotask_application").await;
    let first = poll::slot(one.pool(), 2).await.unwrap().unwrap();
    let second = poll::slot(other.pool(), 2).await.unwrap().unwrap();
    assert_ne!(first.index(), second.index(), "each holder its own slot");
    assert!(
        poll::slot(one.pool(), 2).await.unwrap().is_none(),
        "no third query while two are in flight, on either replica"
    );
    assert!(
        poll::slot(other.pool(), 1).await.unwrap().is_none(),
        "a lowered bound takes no slot above it"
    );
    second.release().await.unwrap();
    let again = poll::slot(other.pool(), 2).await.unwrap().unwrap();
    assert!(again.index() < 2);
    first.release().await.unwrap();
    again.release().await.unwrap();
    let both = [
        poll::slot(one.pool(), 2)
            .await
            .unwrap()
            .expect("a released slot is free"),
        poll::slot(other.pool(), 2)
            .await
            .unwrap()
            .expect("both slots are free"),
    ];
    assert_ne!(both[0].index(), both[1].index());
    assert!(poll::slot(third.pool(), 2).await.unwrap().is_none());
}
