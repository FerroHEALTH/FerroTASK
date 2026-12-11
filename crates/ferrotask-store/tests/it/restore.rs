// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `restore-anchor` and `restore-anchor --lost-instances`
//! (`docs/architecture.md` sections 8.5 and 25.1): the signed epoch after a
//! store restored behind its published heads, the safe mode it enters, the
//! lift it holds back, the verify step that accepts a fork only at a
//! verified epoch, the decision ids of the lost window, and the timers
//! recomputed from state before the lift.

use ferrotask_store::anchor::{self, AnchorError, HeadId};
use ferrotask_store::decision::lost_in_restore;
use ferrotask_store::done::{self, Recovered};
use ferrotask_store::feed::{ChangeSink, FeedError};
use ferrotask_store::journal::check::{self as journal_check, Restore};
use ferrotask_store::journal::{
    EnteredBy, JournalError, SinkView, enter_safe_mode, lift_safe_mode, safe_mode,
};
use ferrotask_store::poll;
use ferrotask_store::recovery::{self, Rearmed};
use ferrotask_store::restore::{
    RestoreError, RestoreFrame, instances_root, lost_instances, restore_anchor,
};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::record::{HeadKind, HeadRecord, Record};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::timer::{self, ClaimInstant};
use ferrotask_store::verify::{self, Finding};
use std::future::Future;

use ferrotask_engine::change::ChangeEvent;
use serde_json::json;
use uuid::Uuid;

use crate::anchor::{Certificates, TestKey, append, sink};
use crate::journal_sink::{POLICY, application, signer};
use crate::support::{admitted, login_as, migrated, run};

const FIRST: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0b01);
const SECOND: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0b02);

/// The stores of one case: the owner, the application role and the signer.
struct Roles {
    owner: Store,
    application: Store,
    signer: Store,
    _postgres: ferrotask_testkit::containers::Postgres,
}

async fn roles() -> Roles {
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    Roles {
        owner,
        application,
        signer,
        _postgres: postgres,
    }
}

/// Publishes checkpoint C1, writes more rows and publishes C2, then rolls
/// the store back to just after C1, as a point-in-time restore between the
/// two does; returns C1's id and C2's published head.
async fn restored_behind(roles: &Roles, sink: &Sink, key: &TestKey) -> (i64, HeadRecord) {
    append(&roles.application, FIRST, 2).await;
    let c1 = anchor::checkpoint(roles.signer.pool(), key).await.unwrap();
    anchor::publish(roles.signer.pool(), sink).await.unwrap();
    append(&roles.application, FIRST, 2).await;
    append(&roles.application, SECOND, 1).await;
    let c2 = anchor::checkpoint(roles.signer.pool(), key).await.unwrap();
    anchor::publish(roles.signer.pool(), sink).await.unwrap();
    let c2_head = sink.latest_head().await.unwrap().unwrap();
    run(
        &roles.owner,
        format!(
            "DELETE FROM head_checkpoint WHERE checkpoint_id = {c2}; \
             DELETE FROM history WHERE (instance_id = '{FIRST}' AND seq > 2) \
               OR instance_id = '{SECOND}'"
        ),
    )
    .await
    .unwrap();
    (c1, c2_head)
}

fn epoch_frame(head: &HeadRecord) -> RestoreFrame {
    serde_json::from_slice(&head.frame).unwrap()
}

#[tokio::test]
async fn the_epoch_supersedes_the_lost_heads_enters_safe_mode_and_chains_on() {
    if !admitted("the_epoch_supersedes_the_lost_heads_enters_safe_mode_and_chains_on") {
        return;
    }
    let roles = roles().await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    let verifier = Certificates(vec![key.certificate()]);
    let (c1, c2_head) = restored_behind(&roles, &sink, &key).await;

    assert_eq!(
        journal_check::Finding::Restore(Restore::CheckpointMissing),
        journal_check::check(roles.application.pool(), None, Some(&c2_head))
            .await
            .unwrap(),
        "the store behind its published head is a restore"
    );
    let refused = anchor::run(roles.signer.pool(), &key, &sink)
        .await
        .unwrap_err();
    assert!(
        matches!(refused, AnchorError::Restore(Restore::CheckpointMissing)),
        "the signer writes no checkpoint before the epoch: {refused:?}"
    );
    let unverified = verify::verify(roles.signer.pool(), &sink, &verifier)
        .await
        .unwrap();
    assert!(
        unverified.findings.contains(&Finding::PublishedUnknown {
            root: hex::encode(c2_head.merkle_root)
        }),
        "a fork with no epoch is tampering: {:?}",
        unverified.findings
    );

    let restored = restore_anchor(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap();
    assert!(
        restored.entered_safe_mode,
        "run before the server, it enters safe mode"
    );
    assert_eq!(Some(c1), restored.behind_checkpoint);
    assert_eq!(1, restored.superseded, "C2 is superseded");
    assert!(restored.restore_point <= restored.window_end);
    assert_eq!(vec![HeadId::Epoch(restored.epoch_id)], restored.heads);
    let mut connection = roles.application.pool().acquire().await.unwrap();
    let mode = safe_mode(&mut connection).await.unwrap().unwrap();
    assert_eq!(EnteredBy::RestoreEpoch, mode.entered_by);
    assert_eq!(restored.journal_seq, mode.journal_seq);
    drop(connection);

    let epoch_head = sink.latest_head().await.unwrap().unwrap();
    assert_eq!(HeadKind::RestoreEpoch, epoch_head.head_kind);
    let RestoreFrame::RestoreEpoch(fields) = epoch_frame(&epoch_head) else {
        panic!("the newest head is the epoch");
    };
    assert_eq!(
        hex::encode(c2_head.merkle_root),
        fields.previous_head,
        "the epoch chains to the newest published head"
    );
    assert_eq!(
        vec![hex::encode(c2_head.merkle_root)],
        fields.superseded_roots
    );
    assert!(matches!(
        journal_check::check(roles.application.pool(), None, Some(&epoch_head))
            .await
            .unwrap(),
        journal_check::Finding::SafeMode(_)
    ));

    let report = verify::verify(roles.signer.pool(), &sink, &verifier)
        .await
        .unwrap();
    assert!(report.verified(), "{:?}", report.findings);
    assert_eq!((1, 1), (report.epochs, report.superseded));

    // The next checkpoint chains to the epoch, and everything still verifies.
    append(&roles.application, SECOND, 1).await;
    let next = anchor::run(roles.signer.pool(), &key, &sink).await.unwrap();
    let stored = anchor::checkpoints(roles.signer.pool()).await.unwrap();
    let newest = stored
        .iter()
        .find(|checkpoint| Some(checkpoint.checkpoint_id) == next.checkpoint)
        .unwrap();
    assert_eq!(
        Some(hex::encode(epoch_head.merkle_root)),
        newest.frame.previous_root,
        "the next checkpoint chains to the epoch"
    );
    let report = verify::verify(roles.signer.pool(), &sink, &verifier)
        .await
        .unwrap();
    assert!(report.verified(), "{:?}", report.findings);
    assert_eq!(
        1, report.superseded,
        "C2 verifies as published, not compared"
    );
}

#[tokio::test]
async fn a_fork_at_an_epoch_whose_signature_does_not_verify_is_refused() {
    if !admitted("a_fork_at_an_epoch_whose_signature_does_not_verify_is_refused") {
        return;
    }
    let roles = roles().await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    let (_, c2_head) = restored_behind(&roles, &sink, &key).await;
    let restored = restore_anchor(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap();

    // Under a verifier that does not hold the anchor key the epoch's
    // signature does not verify, so the superseded head is unknown again.
    let stranger = Certificates(vec![TestKey::new().certificate()]);
    let report = verify::verify(roles.signer.pool(), &sink, &stranger)
        .await
        .unwrap();
    assert!(
        report.findings.contains(&Finding::EpochSignature {
            epoch_id: restored.epoch_id
        }),
        "{:?}",
        report.findings
    );
    assert_eq!(0, report.superseded);

    // An epoch whose packet names the classical Ed25519 algorithm (27) in
    // place of ID 30 verifies under no key.
    let epoch_head = sink.latest_head().await.unwrap().unwrap();
    let mut classical = epoch_head.clone();
    let at = classical
        .signature
        .windows(3)
        .position(|bytes| bytes[0] == 6 && bytes[2] == 30)
        .unwrap();
    classical.signature[at + 2] = 27;
    sink.append(&Record::Head(classical.clone())).await.unwrap();
    let verifier = Certificates(vec![key.certificate()]);
    let report = verify::verify(roles.signer.pool(), &sink, &verifier)
        .await
        .unwrap();
    assert!(
        report.findings.contains(&Finding::PublishedSignature {
            root: hex::encode(classical.merkle_root)
        }),
        "{:?}",
        report.findings
    );
    assert!(
        !report.findings.contains(&Finding::PublishedUnknown {
            root: hex::encode(c2_head.merkle_root)
        }),
        "the stored epoch, which verifies, still supersedes C2"
    );
}

#[tokio::test]
async fn safe_mode_waits_for_the_epoch_and_an_epoch_after_a_failover_commits_in_it() {
    if !admitted("safe_mode_waits_for_the_epoch_and_an_epoch_after_a_failover_commits_in_it") {
        return;
    }
    let roles = roles().await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    append(&roles.application, FIRST, 1).await;
    let view = SinkView {
        highest: None,
        writable: true,
    };

    // A replica found a restore, as after an automatic failover.
    enter_safe_mode(roles.application.pool(), application(), None)
        .await
        .unwrap()
        .unwrap();
    let pending = lift_safe_mode(roles.application.pool(), application(), view, "admin", None)
        .await
        .unwrap_err();
    assert!(
        matches!(pending, JournalError::EpochPending),
        "the server serves no lift before the epoch: {pending:?}"
    );

    let restored = restore_anchor(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap();
    assert!(
        !restored.entered_safe_mode,
        "it commits in the safe mode in effect"
    );
    let mut connection = roles.application.pool().acquire().await.unwrap();
    assert_eq!(
        EnteredBy::Replica,
        safe_mode(&mut connection)
            .await
            .unwrap()
            .unwrap()
            .entered_by
    );
    drop(connection);
    let newest = sink.latest_head().await.unwrap();
    let view = SinkView {
        highest: crate::journal_sink::highest(&sink).await,
        writable: true,
    };
    lift_safe_mode(
        roles.application.pool(),
        application(),
        view,
        "admin",
        newest.as_ref(),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn an_epoch_on_a_store_that_kept_its_identity_enters_safe_mode() {
    if !admitted("an_epoch_on_a_store_that_kept_its_identity_enters_safe_mode") {
        return;
    }
    let roles = roles().await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    append(&roles.application, FIRST, 1).await;
    anchor::run(roles.signer.pool(), &key, &sink).await.unwrap();
    let newest = sink.latest_head().await.unwrap();
    assert_eq!(
        journal_check::Finding::Consistent,
        journal_check::check(roles.application.pool(), None, newest.as_ref())
            .await
            .unwrap(),
        "a snapshot that kept the identity and left nothing behind looks consistent"
    );
    let restored = restore_anchor(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap();
    assert!(restored.entered_safe_mode);
    assert_eq!(0, restored.superseded);
    let newest = sink.latest_head().await.unwrap();
    assert!(
        matches!(
            journal_check::check(roles.application.pool(), None, newest.as_ref())
                .await
                .unwrap(),
            journal_check::Finding::SafeMode(_)
        ),
        "the server then starts in safe mode"
    );
}

#[tokio::test]
async fn the_lost_instance_record_chains_to_the_epoch_once() {
    if !admitted("the_lost_instance_record_chains_to_the_epoch_once") {
        return;
    }
    let roles = roles().await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    let verifier = Certificates(vec![key.certificate()]);
    append(&roles.application, FIRST, 1).await;

    let early = lost_instances(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap_err();
    assert!(matches!(early, RestoreError::NotInSafeMode), "{early:?}");
    restore_anchor(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap();
    let epoch_head = sink.latest_head().await.unwrap().unwrap();
    let lost = [
        Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0c02),
        Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0c01),
    ];
    for instance in lost {
        run(
            &roles.application,
            format!(
                "INSERT INTO lost_instance (safe_mode_id, execution_id) \
                 SELECT max(safe_mode_id), '{instance}' FROM safe_mode"
            ),
        )
        .await
        .unwrap();
    }

    let record = lost_instances(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap();
    let sorted = vec![lost[1], lost[0]];
    assert_eq!(sorted, record.lost_instances);
    assert_eq!(vec![HeadId::Epoch(record.epoch_id)], record.heads);
    let head = sink.latest_head().await.unwrap().unwrap();
    let RestoreFrame::LostInstances(fields) = epoch_frame(&head) else {
        panic!("the newest head is the lost-instance record");
    };
    assert_eq!(hex::encode(epoch_head.merkle_root), fields.previous_head);
    assert_eq!(hex::encode(instances_root(&sorted)), fields.merkle_root);
    let again = lost_instances(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap_err();
    assert!(
        matches!(again, RestoreError::LostInstancesSigned),
        "{again:?}"
    );

    let next = anchor::run(roles.signer.pool(), &key, &sink).await.unwrap();
    let stored = anchor::checkpoints(roles.signer.pool()).await.unwrap();
    let checkpoint = stored
        .iter()
        .find(|checkpoint| Some(checkpoint.checkpoint_id) == next.checkpoint)
        .unwrap();
    assert_eq!(
        Some(hex::encode(head.merkle_root)),
        checkpoint.frame.previous_root,
        "the first checkpoint after the restore chains to the record"
    );
    let report = verify::verify(roles.signer.pool(), &sink, &verifier)
        .await
        .unwrap();
    assert!(report.verified(), "{:?}", report.findings);
    assert_eq!(2, report.epochs);
}

#[tokio::test]
async fn a_decision_id_of_the_lost_window_is_lost_in_the_restore() {
    if !admitted("a_decision_id_of_the_lost_window_is_lost_in_the_restore") {
        return;
    }
    let roles = roles().await;
    run(
        &roles.owner,
        format!(
            "INSERT INTO restore_epoch (record_kind, restore_point, restored_at, restored_leaves, \
             superseded_roots, merkle_root, previous_head, journal_entry, key_id, signature, \
             signed_at, signature_algorithm, hash_algorithm) VALUES ('epoch', \
             '2026-12-01T10:00:00Z', '2026-12-01T12:00:00Z', '[]', ARRAY[]::bytea[], \
             decode(repeat('ab', 32), 'hex'), decode(repeat('cd', 32), 'hex'), \
             decode(repeat('ef', 32), 'hex'), {}, {}, '2026-12-01T12:00:00Z', \
             'openpgp-v6-id30', 'sha-256')",
            crate::support::signed().key_id(),
            crate::support::signed().signature()
        ),
    )
    .await
    .unwrap();
    let at = |millis: u64| uuid::Builder::from_unix_timestamp_millis(millis, &[7; 10]).into_uuid();
    // 2026-12-01T11:00:00Z, inside the lost window.
    let inside = at(1_796_122_800_000);
    let restore_point: jiff::Timestamp = "2026-12-01T10:00:00Z".parse().unwrap();
    assert_eq!(
        Some(restore_point),
        lost_in_restore(roles.application.pool(), inside)
            .await
            .unwrap(),
        "record lost in restore at the restore point"
    );
    // 2026-12-01T13:00:00Z, after the window.
    assert_eq!(
        None,
        lost_in_restore(roles.application.pool(), at(1_796_130_000_000))
            .await
            .unwrap()
    );
    assert_eq!(
        None,
        lost_in_restore(roles.application.pool(), FIRST)
            .await
            .unwrap(),
        "an id that is no UUIDv7 names no instant"
    );
    append(&roles.application, inside, 1).await;
    assert_eq!(
        None,
        lost_in_restore(roles.application.pool(), inside)
            .await
            .unwrap(),
        "a record the store holds is not lost"
    );
}

#[tokio::test]
async fn the_recovery_records_only_the_lost_executions_and_reports_the_restore() {
    if !admitted("the_recovery_records_only_the_lost_executions_and_reports_the_restore") {
        return;
    }
    let roles = roles().await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    let held = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0d01);
    let lost = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0d02);
    crate::records::seed(&roles.owner, held, None, "available").await;
    assert_eq!(
        None,
        recovery::since(roles.application.pool()).await.unwrap(),
        "outside safe mode there is nothing to recover"
    );
    assert_eq!(
        None,
        recovery::report(roles.application.pool()).await.unwrap()
    );

    let restored = restore_anchor(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap();
    let (mode, since) = recovery::since(roles.application.pool())
        .await
        .unwrap()
        .expect("the epoch names the restore point");
    assert_eq!(restored.restore_point, since);
    let recorded = recovery::record_lost(roles.application.pool(), mode, &[held, lost])
        .await
        .unwrap();
    assert_eq!(
        vec![lost],
        recorded,
        "an execution the store holds is not lost"
    );
    assert!(
        recovery::record_lost(roles.application.pool(), mode, &[lost])
            .await
            .unwrap()
            .is_empty(),
        "each is recorded once"
    );

    let report = recovery::report(roles.application.pool())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        Some(restored.epoch_id),
        report.epoch.as_ref().map(|epoch| epoch.id)
    );
    assert_eq!(vec![lost], report.lost_executions);
    assert!(!report.lost_record_signed);
    assert!(report.replayed, "nothing lies above the store's head");
    assert!(!report.erasure_replay_complete);
    assert_eq!(mode.window_sink_seq, report.last_published_seq);

    lost_instances(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap();
    let report = recovery::report(roles.application.pool())
        .await
        .unwrap()
        .unwrap();
    assert!(report.lost_record_signed, "the signed record lists them");
}

/// A change sink that takes every event and does nothing with it.
struct Taken;

impl ChangeSink for Taken {
    fn apply(
        &self,
        _tx: &mut sqlx::PgConnection,
        _event: &ChangeEvent,
    ) -> impl Future<Output = Result<(), FeedError>> + Send {
        std::future::ready(Ok(()))
    }
}

#[tokio::test]
async fn the_poll_reads_the_lost_window_again_from_the_restore_point_once_per_epoch() {
    if !admitted("the_poll_reads_the_lost_window_again_from_the_restore_point_once_per_epoch") {
        return;
    }
    let roles = roles().await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    let pool = roles.application.pool();
    assert_eq!(
        None,
        poll::rewind_for_restore(pool).await.unwrap(),
        "no restore, no rewind"
    );
    restored_behind(&roles, &sink, &key).await;
    let restored = restore_anchor(roles.signer.pool(), &sink, &key, signer(), POLICY)
        .await
        .unwrap();
    // The first poll after the restore records the database clock, which
    // lies after the lost window.
    let ahead = poll::since(pool).await.unwrap();
    assert!(
        restored.restore_point < ahead,
        "the position lies after the restore point"
    );

    assert_eq!(
        Some(restored.restore_point),
        poll::rewind_for_restore(pool).await.unwrap()
    );
    assert_eq!(
        restored.restore_point,
        poll::since(pool).await.unwrap(),
        "the next poll reads from the restore point"
    );
    assert!(
        poll::catching_up(pool).await.unwrap(),
        "the lost window is still to be read"
    );
    assert_eq!(
        None,
        poll::rewind_for_restore(pool).await.unwrap(),
        "an epoch rewinds the position once"
    );

    let caught_up = restored.window_end + jiff::SignedDuration::from_secs(1);
    poll::apply(pool, &[], Some(caught_up), &Taken)
        .await
        .unwrap();
    assert!(
        !poll::catching_up(pool).await.unwrap(),
        "past the time of the restore the poll has read the lost window"
    );
    assert_eq!(None, poll::rewind_for_restore(pool).await.unwrap());
}

/// The live timers of [`crate::executor::EXECUTION`]: kind, due instant and
/// the uid of the record whose scope holds them, by due instant.
async fn live_timers(owner: &Store) -> Vec<(String, jiff::Timestamp, Uuid)> {
    let rows: Vec<(String, i64, Uuid)> = sqlx::query_as(
        "SELECT t.kind, (extract(epoch FROM t.due_at) * 1000000)::bigint, s.record_uid \
         FROM timer t JOIN scope s ON s.scope_id = t.scope_id \
         WHERE t.execution_id = $1 AND t.disarmed_at IS NULL AND t.fired_at IS NULL \
         ORDER BY t.due_at",
    )
    .bind(crate::executor::EXECUTION)
    .fetch_all(owner.pool())
    .await
    .unwrap();
    rows.into_iter()
        .map(|(kind, micros, record)| {
            (
                kind,
                jiff::Timestamp::from_microsecond(micros).unwrap(),
                record,
            )
        })
        .collect()
}

/// Activates [`crate::executor::EXECUTION`] at 12:00 for the subject of
/// `key`, with its definition stored as its artefact's canonical bytes:
/// `dose` waits 30 minutes, `review` times out after two hours and `check`
/// after one and is offered. Returns the three tasks' uids.
async fn timed_execution(roles: &Roles, key: &SubjectKey) -> [Uuid; 3] {
    use crate::executor::{activate, create, group, move_task, task, task_uuid, work_plan};

    let timeout = |after: &str| {
        json!({
            "_type": "TIMEOUT_SPEC",
            "after": {"_type": "Iso8601_duration", "value": after},
            "outcome": "fail"
        })
    };
    let mut dose = task("dose");
    dose["start"] = json!({
        "_type": "START_SPEC",
        "events": [{"_type": "DURATION_EVENT", "duration": {"_type": "Iso8601_duration", "value": "PT30M"}}],
        "override": "prohibited",
        "confirmation": "none"
    });
    let mut review = task("review");
    review["timeout"] = timeout("PT2H");
    let mut check = task("check");
    check["timeout"] = timeout("PT1H");
    let plan = work_plan(&group("body", "parallel", &[dose, review, check]));
    run(
        &roles.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode(repeat('aa', 32), 'hex'), 'tp', 'plan', '1.0.0', {}, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
            crate::support::bytea(&serde_json::to_vec(&plan).unwrap())
        ),
    )
    .await
    .unwrap();
    crate::records::definition(&roles.application).await;
    create(&roles.application, &plan, key).await.unwrap();
    activate(&roles.application, &plan, key).await.unwrap();
    move_task(&roles.application, key, "check", "enable", "available").await;
    let mut uids = [Uuid::nil(); 3];
    for (uid, item) in uids.iter_mut().zip(["dose", "review", "check"]) {
        *uid = task_uuid(&roles.application, key, item, 1).await;
    }
    uids
}

/// Claims and fires every timer due at `at`, one transaction each, and
/// returns each fired timer's kind and due instant.
async fn fire(store: &Store, at: ClaimInstant) -> Vec<(String, jiff::Timestamp)> {
    let mut fired = Vec::new();
    for _ in 0..4 {
        let mut tx = store.pool().begin().await.unwrap();
        let Some(due) = timer::claim_due(&mut tx, "replica", at).await.unwrap() else {
            break;
        };
        let firing = serde_json::value::to_raw_value(&json!({"kind": due.kind})).unwrap();
        timer::mark_fired(&mut tx, &due, &firing).await.unwrap();
        tx.commit().await.unwrap();
        fired.push((due.kind, due.due_at));
    }
    fired
}

/// Records the task `item` of [`crate::executor::EXECUTION`] as done in
/// the lost window, as the CDR shows it.
async fn done_in_lost_window(pool: &sqlx::PgPool, kek: &Kek, item: &str) {
    let recorded = done::record(
        pool,
        kek,
        &[Recovered {
            execution: crate::executor::EXECUTION,
            item_id: item.to_owned(),
            execution_number: 1,
            version: "8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1".to_owned(),
            entry_class: "OBSERVATION".to_owned(),
        }],
    )
    .await
    .unwrap();
    assert_eq!(1, recorded.len());
}

#[tokio::test]
async fn the_timers_are_recomputed_from_state_once_and_fire_only_after_the_lift() {
    if !admitted("the_timers_are_recomputed_from_state_once_and_fire_only_after_the_lift") {
        return;
    }
    let roles = roles().await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let pool = roles.application.pool();
    let kek = Kek::new("kek-a", &[0x4b; 32]).unwrap();
    let lookup = LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap();
    let key = subject::key_for(pool, crate::records::EHR, &lookup, &kek)
        .await
        .unwrap();
    let [dose, review, check] = timed_execution(&roles, &key).await;
    let at = |text: &str| text.parse::<jiff::Timestamp>().unwrap();
    let (half_past, two) = (at("2027-01-04T12:30:00Z"), at("2027-01-04T14:00:00Z"));
    assert_eq!(
        vec![
            ("start/0".to_owned(), half_past, dose),
            ("timeout".to_owned(), at("2027-01-04T13:00:00Z"), check),
            ("timeout".to_owned(), two, review),
        ],
        live_timers(&roles.owner).await
    );
    assert_eq!(
        None,
        recovery::rearm(pool, &kek).await.unwrap(),
        "outside safe mode nothing is recomputed"
    );

    // The restored rows are not trusted: one moved and one lost.
    run(
        &roles.owner,
        format!(
            "UPDATE timer SET due_at = '2030-01-01T00:00:00Z' WHERE idempotency_key = '{dose}/start/0'; \
             DELETE FROM timer WHERE idempotency_key = '{review}/timeout'"
        ),
    )
    .await
    .unwrap();
    restore_anchor(
        roles.signer.pool(),
        &sink,
        &TestKey::new(),
        signer(),
        POLICY,
    )
    .await
    .unwrap();
    // The CDR shows `check` done in the lost window, so its scope is left.
    done_in_lost_window(pool, &kek, "check").await;

    let rearmed = Some(Rearmed {
        executions: 1,
        timers: 2,
    });
    assert_eq!(rearmed, recovery::rearm(pool, &kek).await.unwrap());
    assert_eq!(
        vec![
            ("start/0".to_owned(), half_past, dose),
            ("timeout".to_owned(), two, review),
        ],
        live_timers(&roles.owner).await,
        "each due instant is derived again, and the left scope holds none"
    );
    assert_eq!(
        None,
        recovery::rearm(pool, &kek).await.unwrap(),
        "once per safe mode"
    );
    assert_eq!(
        rearmed,
        recovery::report(pool).await.unwrap().unwrap().rearmed
    );

    let late = ClaimInstant::At(at("2027-01-04T18:00:00Z"));
    assert!(
        fire(&roles.application, late).await.is_empty(),
        "no timer fires before the lift"
    );
    let view = SinkView {
        highest: crate::journal_sink::highest(&sink).await,
        writable: true,
    };
    lift_safe_mode(pool, application(), view, "operator", None)
        .await
        .unwrap();
    assert_eq!(
        vec![
            ("start/0".to_owned(), half_past),
            ("timeout".to_owned(), two)
        ],
        fire(&roles.application, late).await,
        "after the lift each fires once, in due order"
    );
}
