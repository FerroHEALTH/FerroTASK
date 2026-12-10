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
use ferrotask_store::anchor::{self, RecordSigner};
use ferrotask_store::history::{self, ArtefactKind, Body, Record};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::sink::record::SegmentRecord;
use ferrotask_store::store::Store;
use ferrotask_store::verify::{self, Finding, RecordVerifier};
use jiff::Timestamp;
use pgp::types::Password;
use uuid::Uuid;

use crate::support::{admitted, login_as, migrated, run};

const FIRST: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0a01);
const SECOND: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0a02);

/// An anchor key for the suite.
struct TestKey {
    signer: Signer,
    fingerprint: [u8; 32],
}

impl TestKey {
    fn new() -> Self {
        let key = Key::generate(&["FerroTASK anchor key <anchor@ferrotask.invalid>"]).unwrap();
        Self {
            fingerprint: key.fingerprint().as_bytes().try_into().unwrap(),
            signer: key.unlock(&Password::empty()).unwrap(),
        }
    }

    fn certificate(&self) -> Certificate {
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
struct Certificates(Vec<Certificate>);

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
async fn append(store: &Store, instance: Uuid, count: usize) {
    for index in 0..count {
        let mut tx = store.pool().begin().await.unwrap();
        history::append(
            &mut tx,
            instance,
            &Record {
                event_kind: "transition".to_owned(),
                artefact_kind: ArtefactKind::Tp,
                data_category: "default".to_owned(),
                retain_until_micros: 4_000_000_000_000_000,
                body: Body::Clear(format!("{{\"n\":{index}}}").into_bytes()),
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
}

/// A file sink with one open segment.
async fn sink(directory: &std::path::Path) -> Sink {
    let sink = Sink::File(FileSink::new(directory));
    sink.open_segment(SegmentRecord {
        opened_at: Timestamp::from_second(1_000).unwrap(),
        retain_until: Timestamp::from_second(2_000).unwrap(),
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
    assert_eq!(2, stored[0].leaves[0].seq, "the head of the first chain");
    assert_eq!(
        1,
        sink.records().await.unwrap().heads().count(),
        "one head in the sink"
    );

    let report = verify::verify(signer.pool(), &sink, &verifier)
        .await
        .unwrap();
    assert!(report.verified(), "{:?}", report.findings);
    assert_eq!(
        (2, 1, 1),
        (report.chains, report.checkpoints, report.published)
    );

    // The newest row of the first chain goes: the chain still verifies on
    // its own, and the published head finds it.
    run(
        &owner,
        format!("DELETE FROM history WHERE instance_id = '{FIRST}' AND seq = 2"),
    )
    .await
    .unwrap();
    let report = verify::verify(signer.pool(), &sink, &verifier)
        .await
        .unwrap();
    assert_eq!(
        vec![Finding::LeafMissing {
            instance_id: FIRST.to_string(),
            seq: 2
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
    let report = verify::verify(signer.pool(), &sink, &stranger)
        .await
        .unwrap();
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
    let report = verify::verify(signer.pool(), &sink, &verifier)
        .await
        .unwrap();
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
