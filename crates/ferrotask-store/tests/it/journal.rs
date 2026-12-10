// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal outbox: the chain, the hash and the signature each row
//! stores, gap-free sequences under concurrent appends, and the cluster
//! check that enters safe mode.

use std::sync::{Arc, OnceLock};

use ferrohealth_openpgp_pq::certificate::Certificate;
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrohealth_openpgp_pq::mode::Mode;
use ferrohealth_openpgp_pq::signature::read_all;
use ferrotask_store::journal::{
    ClusterIdentity, JournalError, JournalSigner, SigningRole, SinkView, append, enter_safe_mode,
};
use ferrotask_store::store::Store;
use pgp::types::Password;
use serde_json::value::RawValue;
use sha2::{Digest as _, Sha256};

use crate::support::{admitted, login_as, migrated, run};

/// The application journal key every case signs with.
struct Signer {
    key: Key,
    certificate: Certificate,
}

impl JournalSigner for Signer {
    fn role(&self) -> SigningRole {
        SigningRole::Application
    }

    fn fingerprint(&self) -> [u8; 32] {
        self.key.fingerprint().as_bytes().try_into().unwrap()
    }

    fn sign(&self, entry: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        let signature = self
            .key
            .unlock(&Password::empty())?
            .sign(entry, Mode::Binary)?;
        Ok(encode(&[signature], Encoding::Binary)?)
    }
}

fn signer() -> Arc<Signer> {
    static SIGNER: OnceLock<Arc<Signer>> = OnceLock::new();
    Arc::clone(SIGNER.get_or_init(|| {
        let key =
            Key::generate(&["FerroTASK application journal <journal@ferrotask.invalid>"]).unwrap();
        let certificate = key.certificate().clone();
        Arc::new(Signer { key, certificate })
    }))
}

fn entry(n: usize) -> Box<RawValue> {
    RawValue::from_string(format!(r#"{{"type":"setting","n":{n}}}"#)).unwrap()
}

/// A replica that has read nothing of the sink yet.
const UNREAD: SinkView = SinkView {
    highest: None,
    writable: true,
};

async fn append_one(store: &Store, n: usize) -> Result<i64, JournalError> {
    let mut tx = store.pool().begin().await.unwrap();
    let appended = append(&mut tx, signer().as_ref(), &entry(n), UNREAD).await?;
    tx.commit().await.unwrap();
    Ok(appended.seq)
}

/// The fields of a stored frame the chain test reads.
#[derive(serde::Deserialize)]
struct Framed {
    seq: i64,
    signing_role: String,
}

type OutboxRow = (i64, Option<Vec<u8>>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>);

async fn outbox(store: &Store) -> Vec<OutboxRow> {
    sqlx::query_as(
        "SELECT seq, prev_hash, entry, signature, entry_hash, key_id FROM journal_outbox ORDER BY seq",
    )
    .fetch_all(store.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn each_entry_chains_to_the_last_hashes_its_frame_and_verifies() {
    if !admitted("each_entry_chains_to_the_last_hashes_its_frame_and_verifies") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    for n in 1..=3 {
        assert_eq!(
            i64::try_from(n).unwrap(),
            append_one(&application, n).await.unwrap()
        );
    }
    let rows = outbox(&owner).await;
    assert_eq!(3, rows.len());
    let mut previous: Option<Vec<u8>> = None;
    for (seq, prev_hash, frame, signature, entry_hash, key_id) in rows {
        assert_eq!(
            previous, prev_hash,
            "entry {seq} names the last entry's hash"
        );
        assert_eq!(
            Sha256::digest(&frame).as_slice(),
            entry_hash.as_slice(),
            "entry {seq} hashes its stored frame"
        );
        assert_eq!(
            signer().fingerprint().as_slice(),
            key_id.as_slice(),
            "entry {seq} names its key"
        );
        let packets = read_all(&signature).unwrap();
        signer()
            .certificate
            .verify(&packets[0].signature, frame.as_slice())
            .unwrap();
        let framed: Framed = serde_json::from_slice(&frame).unwrap();
        assert_eq!(seq, framed.seq, "the frame names its seq");
        assert_eq!("application", framed.signing_role);
        previous = Some(entry_hash);
    }
    let (head_seq, head_hash): (i64, Vec<u8>) =
        sqlx::query_as("SELECT seq, entry_hash FROM journal_head")
            .fetch_one(owner.pool())
            .await
            .unwrap();
    assert_eq!((3, previous.unwrap()), (head_seq, head_hash), "the head");
}

#[tokio::test]
async fn concurrent_appends_take_gap_free_sequences_in_commit_order() {
    if !admitted("concurrent_appends_take_gap_free_sequences_in_commit_order") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let racers: Vec<_> = (1..=8)
        .map(|n| {
            let store = application.clone();
            tokio::spawn(async move { append_one(&store, n).await.unwrap() })
        })
        .collect();
    let mut seqs = Vec::new();
    for racer in racers {
        seqs.push(racer.await.unwrap());
    }
    seqs.sort_unstable();
    assert_eq!((1..=8).collect::<Vec<i64>>(), seqs, "every sequence once");
    let rows = outbox(&owner).await;
    for pair in rows.windows(2) {
        assert_eq!(
            Some(&pair[0].4),
            pair[1].1.as_ref(),
            "entry {} chains to entry {}",
            pair[1].0,
            pair[0].0
        );
    }
}

#[tokio::test]
async fn a_changed_cluster_identity_refuses_the_append_and_enters_safe_mode() {
    if !admitted("a_changed_cluster_identity_refuses_the_append_and_enters_safe_mode") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    append_one(&application, 1).await.unwrap();
    run(
        &owner,
        "UPDATE journal_head SET cluster_timeline = cluster_timeline + 1",
    )
    .await
    .unwrap();
    let refused = append_one(&application, 2).await.unwrap_err();
    let JournalError::ClusterChanged { recorded, current } = refused else {
        panic!("a changed timeline, not {refused:?}");
    };
    assert_eq!(
        ClusterIdentity {
            system_identifier: current.system_identifier,
            timeline: current.timeline + 1,
        },
        recorded,
        "the recorded identity is kept"
    );
    assert_eq!(1, outbox(&owner).await.len(), "nothing written");
    let entered = enter_safe_mode(application.pool(), signer().as_ref(), None)
        .await
        .unwrap();
    assert_eq!(Some(2), entered, "the safe mode entry follows the head");
    let (state, journal_seq, window_store, window_sink): (String, i64, i64, i64) = sqlx::query_as(
        "SELECT state, journal_seq, window_store_seq, window_sink_seq FROM safe_mode",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        ("entered".to_owned(), 2, 1, 0),
        (state, journal_seq, window_store, window_sink)
    );
    let refused = append_one(&application, 3).await.unwrap_err();
    assert!(matches!(refused, JournalError::SafeMode), "{refused:?}");
    assert_eq!(
        None,
        enter_safe_mode(application.pool(), signer().as_ref(), None)
            .await
            .unwrap(),
        "entered once"
    );
    assert_eq!(2, outbox(&owner).await.len(), "one safe mode entry");
}
