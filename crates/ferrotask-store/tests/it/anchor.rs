// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The signer role's head checkpoints, published to the sink, and the
//! verify step: a published aggregate head verifies against its stored
//! leaves, a changed leaf list fails it, rows deleted from the newest end of
//! a chain are found against the published head, and a signature by a key
//! no certificate holds does not verify.

use ferrohealth_openpgp_pq::certificate::Certificate;
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::{Key, Signer};
use ferrohealth_openpgp_pq::mode::Mode;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::anchor::{self, RecordSigner};
use ferrotask_store::history::{self, Body, Record};
use ferrotask_store::journal::JournalError;
use ferrotask_store::journal::check::{self, Restore};
use ferrotask_store::journal::lift::LiftError;
use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::signed_time::SignedTime;
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::sink::record::SegmentRecord;
use ferrotask_store::store::Store;
use ferrotask_store::verify::{Finding, RecordVerifier};
use pgp::types::Password;
use uuid::Uuid;

use crate::support::{admitted, login_as, migrated, run};

const FIRST: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0a01);
const SECOND: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0a02);

/// An anchor key for the suite.
pub(crate) struct TestKey {
    signer: Signer,
    fingerprint: [u8; 32],
}

impl TestKey {
    pub(crate) fn new() -> Self {
        let key = Key::generate(&["FerroTASK anchor key <anchor@ferrotask.invalid>"]).unwrap();
        Self {
            fingerprint: key.fingerprint().as_bytes().try_into().unwrap(),
            signer: key.unlock(&Password::empty()).unwrap(),
        }
    }

    pub(crate) fn certificate(&self) -> Certificate {
        self.signer.certificate().clone()
    }
}

impl RecordSigner for TestKey {
    fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }

    fn sign(&self, frame: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        Ok(encode(
            &[self.signer.sign(frame, Mode::Binary)?],
            Encoding::Binary,
        )?)
    }
}

/// The certificates the suite's verifier holds.
pub(crate) struct Certificates(pub(crate) Vec<Certificate>);

impl RecordVerifier for Certificates {
    fn verifies(&self, key_id: &[u8], frame: &[u8], signature: &[u8]) -> bool {
        self.0
            .iter()
            .find(|certificate| certificate.fingerprint().as_bytes() == key_id)
            .is_some_and(|certificate| {
                ferrohealth_openpgp_pq::signature::read_all(signature).is_ok_and(|signatures| {
                    signatures
                        .iter()
                        .all(|one| certificate.verify(&one.signature, frame).is_ok())
                })
            })
    }
}

/// Appends `count` rows to `instance`'s chain as `store`.
pub(crate) async fn append(store: &Store, instance: Uuid, count: usize) {
    for index in 0..count {
        let mut tx = store.pool().begin().await.unwrap();
        history::append(
            &mut tx,
            instance,
            &Record {
                event_kind: "transition".to_owned(),
                artefact_kind: ArtefactKind::Tp,
                data_category: "default".to_owned(),
                body: Body::Clear(format!("{{\"n\":{index}}}").into_bytes()),
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
}

/// A file sink with one open segment.
pub(crate) async fn sink(directory: &std::path::Path) -> Sink {
    let sink = Sink::File(FileSink::new(directory));
    sink.open_segment(SegmentRecord {
        opened_at: SignedTime::from_microsecond(1_000_000_000).unwrap(),
        retain_until: SignedTime::from_microsecond(2_000_000_000).unwrap(),
    })
    .await
    .unwrap();
    sink
}

#[tokio::test]
async fn a_published_head_verifies_and_a_truncated_chain_fails_it() {
    if !admitted("a_published_head_verifies_and_a_truncated_chain_fails_it") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    append(&application, FIRST, 3).await;
    append(&application, SECOND, 2).await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    let verifier = Certificates(vec![key.certificate()]);

    let checkpoint = anchor::checkpoint(signer.pool(), &key).await.unwrap();
    let published = anchor::publish(signer.pool(), &sink).await.unwrap();
    assert_eq!(
        vec![checkpoint],
        published,
        "the new checkpoint is published"
    );
    assert!(
        anchor::publish(signer.pool(), &sink)
            .await
            .unwrap()
            .is_empty(),
        "a published checkpoint is published once"
    );
    let stored = anchor::checkpoints(signer.pool()).await.unwrap();
    assert_eq!(2, stored[0].leaves.len(), "one leaf per active chain");
    assert_eq!(
        FIRST.to_string(),
        stored[0].leaves[0].instance_id,
        "sorted by instance id"
    );
    assert_eq!(3, stored[0].leaves[0].seq, "the head of the first chain");
    assert_eq!(
        1,
        sink.records().await.unwrap().heads().count(),
        "one head in the sink"
    );

    let report = crate::journal_sink::verified(signer.pool(), &sink, &verifier).await;
    assert!(report.verified(), "{:?}", report.findings);
    assert_eq!(
        (2, 1, 1),
        (report.chains, report.checkpoints, report.published)
    );

    // The newest row of the first chain goes: the chain still verifies on
    // its own, and the published head finds it.
    run(
        &owner,
        format!("DELETE FROM history WHERE instance_id = '{FIRST}' AND seq = 3"),
    )
    .await
    .unwrap();
    let report = crate::journal_sink::verified(signer.pool(), &sink, &verifier).await;
    assert_eq!(
        vec![Finding::LeafMissing {
            instance_id: FIRST.to_string(),
            seq: 3
        }],
        report.findings,
        "the truncated chain is found against the published head"
    );
}

#[tokio::test]
async fn a_changed_leaf_list_or_a_foreign_signature_fails_the_head() {
    if !admitted("a_changed_leaf_list_or_a_foreign_signature_fails_the_head") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    append(&application, FIRST, 2).await;
    append(&application, SECOND, 1).await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    anchor::checkpoint(signer.pool(), &key).await.unwrap();
    anchor::checkpoint(signer.pool(), &key).await.unwrap();
    anchor::publish(signer.pool(), &sink).await.unwrap();
    let stored = anchor::checkpoints(signer.pool()).await.unwrap();
    assert_eq!(
        stored[1].frame.previous_root.as_deref(),
        Some(stored[0].frame.merkle_root.as_str()),
        "a checkpoint chains to the one before it"
    );

    // A verifier that holds another key's certificate accepts none of them.
    let stranger = Certificates(vec![TestKey::new().certificate()]);
    let report = crate::journal_sink::verified(signer.pool(), &sink, &stranger).await;
    assert!(
        report.findings.contains(&Finding::CheckpointSignature {
            checkpoint_id: stored[0].checkpoint_id
        }),
        "{:?}",
        report.findings
    );

    // A leaf dropped from the stored list fails the root.
    run(
        &owner,
        format!(
            "ALTER TABLE head_checkpoint DISABLE TRIGGER head_checkpoint_immutable; \
             UPDATE head_checkpoint SET leaves = leaves - 1, leaf_count = 1 WHERE checkpoint_id = {}; \
             ALTER TABLE head_checkpoint ENABLE TRIGGER head_checkpoint_immutable",
            stored[1].checkpoint_id
        ),
    )
    .await
    .unwrap();
    let verifier = Certificates(vec![key.certificate()]);
    let report = crate::journal_sink::verified(signer.pool(), &sink, &verifier).await;
    assert!(
        report.findings.contains(&Finding::CheckpointLeaves {
            checkpoint_id: stored[1].checkpoint_id
        }),
        "{:?}",
        report.findings
    );
}

#[tokio::test]
async fn a_checkpoint_is_changed_by_no_one_and_marked_published_once() {
    if !admitted("a_checkpoint_is_changed_by_no_one_and_marked_published_once") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    append(&application, FIRST, 1).await;
    let key = TestKey::new();
    let id = anchor::checkpoint(signer.pool(), &key).await.unwrap();
    for statement in [
        format!("UPDATE head_checkpoint SET leaf_count = 0 WHERE checkpoint_id = {id}"),
        format!("DELETE FROM head_checkpoint WHERE checkpoint_id = {id}"),
    ] {
        assert!(
            run(&signer, statement.clone()).await.is_err(),
            "{statement} is refused"
        );
    }
    run(
        &signer,
        format!("UPDATE head_checkpoint SET published_at = now() WHERE checkpoint_id = {id}"),
    )
    .await
    .unwrap();
    assert!(
        run(
            &signer,
            format!("UPDATE head_checkpoint SET published_at = now() WHERE checkpoint_id = {id}")
        )
        .await
        .is_err(),
        "the mark is set once"
    );
    assert!(
        run(
            &application,
            format!("UPDATE head_checkpoint SET published_at = NULL WHERE checkpoint_id = {id}")
        )
        .await
        .is_err(),
        "the application role sets no mark"
    );
}

const DAY_MICROS: i64 = 86_400_000_000;

/// Writes one valid chain of `instance` as the owner, a row per age in
/// days, each recorded that long ago.
async fn aged_chain(owner: &Store, instance: Uuid, ages: &[i64]) {
    let now = ferrotask_store::clock::now(owner.pool())
        .await
        .unwrap()
        .as_microsecond();
    let mut prev: Option<[u8; 32]> = None;
    for (seq, age) in ages.iter().enumerate() {
        let seq = i64::try_from(seq).unwrap() + ferrotask_store::chain::ORIGIN;
        let recorded = now - age * DAY_MICROS;
        let hash = ferrotask_store::chain::hash(&ferrotask_store::chain::Link {
            hash_algorithm: "sha-256",
            instance_id: *instance.as_bytes(),
            seq,
            prev_hash: prev,
            event_kind: "transition",
            recorded_at_micros: recorded,
            artefact_kind: "tp",
            data_category: "default",
            key_id: None,
            seal_algorithm: None,
            body: b"{}",
        })
        .unwrap();
        let prev_sql = prev.map_or_else(|| "NULL".to_owned(), |prev| crate::support::bytea(&prev));
        run(
            owner,
            format!(
                "INSERT INTO history (instance_id, seq, event_kind, recorded_at, artefact_kind, \
                 data_category, body, prev_hash, chain_hash, hash_algorithm) \
                 VALUES ('{instance}', {seq}, 'transition', \
                 'epoch'::timestamptz + {recorded} * interval '1 microsecond', 'tp', 'default', \
                 '\\x7b7d', {prev_sql}, {}, 'sha-256')",
                crate::support::bytea(&hash)
            ),
        )
        .await
        .unwrap();
        prev = Some(hash);
    }
}

#[tokio::test]
async fn the_signer_anchors_the_expired_segment_and_the_purged_chain_verifies() {
    if !admitted("the_signer_anchors_the_expired_segment_and_the_purged_chain_verifies") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    let retention = login_as(&postgres, &owner, "ferrotask_retention").await;
    crate::support::approve_setting(
        &owner,
        "retention",
        r#"{"default_days":365,"floor_days":365,"floor_assessment":"DPIA-2026-14"}"#,
    )
    .await;
    aged_chain(&owner, FIRST, &[400, 400, 400, 10]).await;
    aged_chain(&owner, SECOND, &[10, 400]).await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    let verifier = Certificates(vec![key.certificate()]);

    let run = anchor::run(signer.pool(), &key, &sink).await.unwrap();
    assert_eq!(
        1,
        run.anchors.len(),
        "one segment: the first chain's three oldest rows"
    );
    assert_eq!(1, run.published.len(), "its checkpoint is published");
    let range: (i64, i64) =
        sqlx::query_as("SELECT first_seq, last_seq FROM history_anchor WHERE instance_id = $1")
            .bind(FIRST)
            .fetch_one(owner.pool())
            .await
            .unwrap();
    assert_eq!(
        (1, 3),
        range,
        "the oldest run past retention, not the newer row"
    );
    assert!(
        anchor::anchors(signer.pool(), &key)
            .await
            .unwrap()
            .is_empty(),
        "a covered segment is anchored once"
    );

    assert_eq!(
        3,
        ferrotask_store::retention::purge(retention.pool())
            .await
            .unwrap(),
        "the retention role deletes exactly the anchored segment"
    );
    let report = crate::journal_sink::verified(signer.pool(), &sink, &verifier).await;
    assert!(report.verified(), "{:?}", report.findings);
    assert_eq!(1, report.anchors);

    // Under another key's certificate the anchor does not verify, and the
    // remaining chain has no anchor to start from.
    let stranger = Certificates(vec![TestKey::new().certificate()]);
    let findings = crate::journal_sink::verified(signer.pool(), &sink, &stranger)
        .await
        .findings;
    assert!(
        findings.contains(&Finding::UnanchoredGap {
            instance_id: FIRST,
            oldest_seq: 4
        }),
        "{findings:?}"
    );
}

#[tokio::test]
async fn the_journal_check_finds_a_chain_cut_behind_the_newest_published_checkpoint() {
    if !admitted("the_journal_check_finds_a_chain_cut_behind_the_newest_published_checkpoint") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    append(&application, FIRST, 3).await;
    append(&application, SECOND, 2).await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    let key = TestKey::new();
    let checkpoint = anchor::checkpoint(signer.pool(), &key).await.unwrap();
    anchor::publish(signer.pool(), &sink).await.unwrap();
    let newest = sink.latest_head().await.unwrap().unwrap();
    assert_eq!(
        check::Finding::Consistent,
        check::check(application.pool(), None, Some(&newest))
            .await
            .unwrap(),
        "the store holds every chain head the newest checkpoint names"
    );

    // The newest row of the first chain goes, as a snapshot restored behind
    // the published checkpoint loses it.
    run(
        &owner,
        format!("DELETE FROM history WHERE instance_id = '{FIRST}' AND seq = 3"),
    )
    .await
    .unwrap();
    assert_eq!(
        check::Finding::Restore(Restore::HeadsMissing {
            checkpoint_id: checkpoint,
            missing: 1
        }),
        check::check(application.pool(), None, Some(&newest))
            .await
            .unwrap(),
        "the cut chain is a restore"
    );

    // A restore epoch that supersedes the checkpoint takes it out of the
    // comparison.
    let epoch_signature = crate::support::signed();
    run(
        &owner,
        format!(
            "INSERT INTO restore_epoch (record_kind, restore_point, restored_at, restored_leaves, \
             superseded_roots, merkle_root, previous_head, journal_entry, key_id, signature, \
             signed_at, signature_algorithm, hash_algorithm) VALUES ('epoch', \
             now() - interval '1 hour', now(), '[]', ARRAY[{}], \
             decode(repeat('ab', 32), 'hex'), decode(repeat('cd', 32), 'hex'), \
             decode(repeat('ef', 32), 'hex'), {}, {}, now(), 'openpgp-v6-id30', 'sha-256')",
            crate::support::bytea(&newest.merkle_root),
            epoch_signature.key_id(),
            epoch_signature.signature()
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        check::Finding::Consistent,
        check::check(application.pool(), None, Some(&newest))
            .await
            .unwrap(),
        "a superseded checkpoint is no longer compared"
    );

    // A sink head whose checkpoint the store does not hold is a restore too.
    let mut stranger = newest.clone();
    stranger.merkle_root = [0x5a; 32];
    assert_eq!(
        check::Finding::Restore(Restore::CheckpointMissing),
        check::check(application.pool(), None, Some(&stranger))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn safe_mode_is_not_left_while_the_store_lacks_a_published_chain_head() {
    if !admitted("safe_mode_is_not_left_while_the_store_lacks_a_published_chain_head") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    append(&application, FIRST, 3).await;
    let directory = tempfile::tempdir().unwrap();
    let sink = sink(directory.path()).await;
    anchor::checkpoint(signer.pool(), &TestKey::new())
        .await
        .unwrap();
    anchor::publish(signer.pool(), &sink).await.unwrap();
    run(
        &owner,
        format!("DELETE FROM history WHERE instance_id = '{FIRST}' AND seq = 3"),
    )
    .await
    .unwrap();
    enter_safe_mode(application.pool(), crate::journal_sink::application(), None)
        .await
        .unwrap()
        .expect("the store enters safe mode");

    let refused = crate::journal_sink::lift(&application, &sink)
        .await
        .unwrap_err();
    assert!(
        matches!(
            refused,
            LiftError::Journal(JournalError::HeadsMissing(Restore::HeadsMissing { .. }))
        ),
        "safe mode is not left while the head is missing: {refused:?}"
    );
}
