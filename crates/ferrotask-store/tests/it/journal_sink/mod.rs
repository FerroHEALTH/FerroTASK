// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal against the out-of-store sink: the publisher's order, its
//! mark of a held entry and its stop at a fork, the outage that takes only
//! a halt, the check that tells a restore from a consistent store, the
//! fork resolution, the replay with its refusals, and the segments with
//! their anchors and state checkpoints.

use std::sync::OnceLock;

use ferrohealth_openpgp_pq::certificate::Certificate;
use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrohealth_openpgp_pq::mode::Mode;
use ferrotask_store::journal::check::{Finding, Restore, check};
use ferrotask_store::journal::fork::resolve_fork;
use ferrotask_store::journal::lift::{LiftError, Lifted, erasures_of, lift_safe_mode, read_sink};
use ferrotask_store::journal::publish::{Outcome, SegmentPolicy, publish};
use ferrotask_store::journal::replay::{Keyring, Refusal, ReplayError, Replayed, Report, replay};
use ferrotask_store::journal::safe_mode::enter_safe_mode;
use ferrotask_store::journal::segment::{ChainError, anchor, verify_chain};
use ferrotask_store::journal::{
    Appended, JournalError, JournalSigner, SigningRole, SinkHead, SinkView, append,
};
use ferrotask_store::settings::current;
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::sink::record::{JournalRecord, Record};
use ferrotask_store::store::Store;
use pgp::composed::{KeyType, SecretKeyParamsBuilder};
use pgp::crypto::hash::HashAlgorithm;
use pgp::packet::{SignatureConfig, SignatureType, Subpacket, SubpacketData};
use pgp::types::{KeyDetails as _, KeyVersion, Password, Timestamp};
use rand::rngs::OsRng;
use serde_json::value::RawValue;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;

use crate::support::{admitted, login_as, migrated, run};

/// One role's journal key.
pub(crate) struct RoleKey {
    role: SigningRole,
    key: Key,
}

impl JournalSigner for RoleKey {
    fn role(&self) -> SigningRole {
        self.role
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

impl RoleKey {
    fn certificate(&self) -> Certificate {
        self.key.certificate().clone()
    }
}

/// The three roles' journal keys, made once.
fn keys() -> &'static [RoleKey; 3] {
    static KEYS: OnceLock<[RoleKey; 3]> = OnceLock::new();
    KEYS.get_or_init(|| {
        [
            SigningRole::Application,
            SigningRole::Privacy,
            SigningRole::Signer,
        ]
        .map(|role| RoleKey {
            role,
            key: Key::generate(&[&format!(
                "FerroTASK {} journal <journal@ferrotask.invalid>",
                role.name()
            )])
            .unwrap(),
        })
    })
}

pub(crate) fn application() -> &'static RoleKey {
    &keys()[0]
}

pub(crate) fn privacy() -> &'static RoleKey {
    &keys()[1]
}

pub(crate) fn signer() -> &'static RoleKey {
    &keys()[2]
}

pub(crate) fn keyring() -> Keyring {
    Keyring::new(
        application().certificate(),
        privacy().certificate(),
        signer().certificate(),
    )
}

pub(crate) const POLICY: SegmentPolicy = SegmentPolicy {
    interval_months: 1,
    period_days: 1095,
};

pub(crate) const UNREAD: SinkView = SinkView {
    highest: None,
    writable: true,
};

pub(crate) fn sink() -> (TempDir, Sink) {
    let directory = tempfile::tempdir().unwrap();
    let sink = Sink::File(FileSink::new(directory.path()));
    (directory, sink)
}

/// Reads `sink` whole under [`keyring`], as a server does by itself, then
/// lifts safe mode under the application's key.
pub(crate) async fn lift(store: &Store, sink: &Sink) -> Result<Lifted, LiftError> {
    lift_under(store, sink, &keyring()).await
}

/// As [`lift`], with the sink read under `keys`.
pub(crate) async fn lift_under(
    store: &Store,
    sink: &Sink,
    keys: &Keyring,
) -> Result<Lifted, LiftError> {
    read_sink(store.pool(), sink, keys).await?;
    lift_safe_mode(store.pool(), sink, application(), "operator").await
}

/// A settings step entry the replay can apply.
fn setting(n: usize) -> Box<RawValue> {
    RawValue::from_string(format!(
        r#"{{"type":"setting","step":"approved","group":"limits","schema_version":1,"replaces":null,"proposal":null,"proposer":"a{n}","approver":"a{n}","refuser":null,"value":{{"n":{n}}}}}"#
    ))
    .unwrap()
}

fn typed(kind: &str) -> Box<RawValue> {
    RawValue::from_string(format!(r#"{{"type":"{kind}"}}"#)).unwrap()
}

/// Commits `entry` under `key` with `view`, writing a settings row when it
/// is one.
async fn commit(
    store: &Store,
    key: &RoleKey,
    entry: &RawValue,
    view: SinkView,
) -> Result<Appended, JournalError> {
    let mut tx = store.pool().begin().await.unwrap();
    let appended = append(&mut tx, key, entry, view).await?;
    if entry.get().contains(r#""type":"setting""#) {
        sqlx::query(
            "INSERT INTO setting (setting_group, schema_version, value, state, proposer, approver, \
             journal_seq, journal_entry) VALUES ('limits', 1, '{}'::jsonb, 'approved', 'a', 'a', $1, $2)",
        )
        .bind(appended.seq)
        .bind(appended.entry_hash.as_slice())
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    Ok(appended)
}

/// The time every hand-made record's change was made.
const MADE_AT: &str = r#""made_at":"2025-12-10T00:00:00.000000Z","#;

/// A sink record at `seq` chained to `prev`, signed by `key` while its
/// frame names `claimed` as its role.
fn record(
    key: &RoleKey,
    claimed: &str,
    seq: i64,
    prev: Option<[u8; 32]>,
    entry: &RawValue,
) -> JournalRecord {
    timed_record(key, claimed, seq, prev, MADE_AT, entry)
}

/// A sink record as [`record`] makes it, whose frame names `made_at`, a
/// `made_at` member with its trailing comma or nothing.
fn timed_record(
    key: &RoleKey,
    claimed: &str,
    seq: i64,
    prev: Option<[u8; 32]>,
    made_at: &str,
    entry: &RawValue,
) -> JournalRecord {
    let frame = format!(
        r#"{{"seq":{seq},"prev_hash":{},"cluster_system_identifier":7,"cluster_timeline":1,"signing_role":"{claimed}",{made_at}"entry":{}}}"#,
        prev.map_or("null".to_owned(), |hash| format!("\"{}\"", hex::encode(hash))),
        entry.get()
    )
    .into_bytes();
    JournalRecord {
        seq,
        prev_hash: prev,
        entry_hash: Sha256::digest(&frame).into(),
        signature: key.sign(&frame).unwrap(),
        entry: frame,
        key_id: key.fingerprint(),
        signature_algorithm: "openpgp-v6-id30".to_owned(),
        hash_algorithm: "sha-256".to_owned(),
    }
}

pub(crate) async fn highest(sink: &Sink) -> Option<SinkHead> {
    sink.highest_journal()
        .await
        .unwrap()
        .map(|(seq, entry_hash)| SinkHead { seq, entry_hash })
}

async fn published(store: &Store) -> Vec<(i64, bool, Option<i64>)> {
    sqlx::query_as(
        "SELECT seq, published_at IS NOT NULL, superseded_by FROM journal_outbox ORDER BY seq, superseded_by NULLS FIRST",
    )
    .fetch_all(store.pool())
    .await
    .unwrap()
}

pub(crate) async fn highest_after_publish(store: &Store, sink: &Sink) -> Option<SinkHead> {
    let run = publish(store.pool(), sink, POLICY).await.unwrap();
    assert_eq!(Outcome::Clean, run.outcome);
    run.highest
}

/// The verify report over the store at `pool` and `sink`, with the anchor
/// signatures checked by `anchors` and the journal under [`keyring`].
pub(crate) async fn verified(
    pool: &sqlx::PgPool,
    sink: &Sink,
    anchors: &dyn ferrotask_store::verify::RecordVerifier,
) -> ferrotask_store::verify::Report {
    ferrotask_store::verify::verify(pool, sink, anchors, &keyring())
        .await
        .unwrap()
}

/// Replays the window of `pool`'s safe mode from `sink` against a CDR that
/// serves no template.
async fn replayed(pool: &sqlx::PgPool, sink: &Sink) -> Result<Report, ReplayError> {
    replay(pool, sink, &keyring(), &crate::support::Served::default()).await
}

mod forks;
mod gap;
mod lift;
mod made_at;
mod pre_bump;
mod publisher;
mod replay;
mod restore_check;
mod segments;
mod verify;
