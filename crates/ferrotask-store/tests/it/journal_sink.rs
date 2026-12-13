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
use ferrotask_store::journal::publish::{Outcome, SegmentPolicy, publish};
use ferrotask_store::journal::replay::{Keyring, Refusal, ReplayError, Replayed, Report, replay};
use ferrotask_store::journal::segment::{ChainError, anchor, verify_chain};
use ferrotask_store::journal::{
    Appended, JournalError, JournalSigner, SigningRole, SinkHead, SinkView, append,
    enter_safe_mode, lift_safe_mode,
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

/// A sink record at `seq` chained to `prev`, signed by `key` while its
/// frame names `claimed` as its role.
fn record(
    key: &RoleKey,
    claimed: &str,
    seq: i64,
    prev: Option<[u8; 32]>,
    entry: &RawValue,
) -> JournalRecord {
    let frame = format!(
        r#"{{"seq":{seq},"prev_hash":{},"cluster_system_identifier":7,"cluster_timeline":1,"signing_role":"{claimed}","entry":{}}}"#,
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

#[tokio::test]
async fn a_failed_transaction_leaves_no_row_and_no_sink_entry() {
    if !admitted("a_failed_transaction_leaves_no_row_and_no_sink_entry") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let (_directory, sink) = sink();
    let mut tx = store.pool().begin().await.unwrap();
    append(&mut tx, application(), &setting(1), UNREAD)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let run = publish(store.pool(), &sink, POLICY).await.unwrap();
    assert!(run.appended.is_empty(), "nothing to publish");
    assert!(published(&owner).await.is_empty(), "no outbox row");
    assert_eq!(None, highest(&sink).await, "no sink entry");
}

#[tokio::test]
async fn the_publisher_appends_in_order_marks_a_held_entry_and_stops_at_a_fork() {
    if !admitted("the_publisher_appends_in_order_marks_a_held_entry_and_stops_at_a_fork") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let (_directory, sink) = sink();
    let first = commit(&store, application(), &setting(1), UNREAD)
        .await
        .unwrap();
    let run = publish(store.pool(), &sink, POLICY).await.unwrap();
    assert_eq!(vec![1], run.appended);

    let second = commit(&store, application(), &setting(2), UNREAD)
        .await
        .unwrap();
    let held: (Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT entry, signature FROM journal_outbox WHERE seq = 2")
            .fetch_one(owner.pool())
            .await
            .unwrap();
    sink.append(&Record::Journal(JournalRecord {
        seq: 2,
        prev_hash: Some(first.entry_hash),
        entry_hash: second.entry_hash,
        entry: held.0,
        signature: held.1,
        key_id: application().fingerprint(),
        signature_algorithm: "openpgp-v6-id30".to_owned(),
        hash_algorithm: "sha-256".to_owned(),
    }))
    .await
    .unwrap();
    commit(&store, application(), &setting(3), UNREAD)
        .await
        .unwrap();
    let run = publish(store.pool(), &sink, POLICY).await.unwrap();
    assert_eq!(
        vec![2],
        run.marked,
        "the held entry is marked, not appended"
    );
    assert_eq!(vec![3], run.appended);
    assert_eq!(Outcome::Clean, run.outcome);

    let third = highest(&sink).await.unwrap();
    sink.append(&Record::Journal(record(
        application(),
        "application",
        4,
        Some(third.entry_hash),
        &setting(40),
    )))
    .await
    .unwrap();
    commit(&store, application(), &setting(4), UNREAD)
        .await
        .unwrap();
    commit(&store, application(), &setting(5), UNREAD)
        .await
        .unwrap();
    let run = publish(store.pool(), &sink, POLICY).await.unwrap();
    assert_eq!(Outcome::Fork { seq: 4 }, run.outcome, "another entry at 4");
    assert!(run.appended.is_empty(), "nothing above the fork publishes");
    assert_eq!(4, highest(&sink).await.unwrap().seq);
    let unpublished: i64 =
        sqlx::query_scalar("SELECT count(*) FROM journal_outbox WHERE published_at IS NULL")
            .fetch_one(owner.pool())
            .await
            .unwrap();
    assert_eq!(2, unpublished, "rows 4 and 5 wait");
}

#[tokio::test]
async fn while_the_sink_cannot_be_written_only_a_halt_and_a_safe_mode_entry_are_taken() {
    if !admitted("while_the_sink_cannot_be_written_only_a_halt_and_a_safe_mode_entry_are_taken") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let outage = SinkView {
        highest: None,
        writable: false,
    };
    for kind in ["setting", "approval", "grant_withdrawn", "halt_release"] {
        let refused = commit(&store, application(), &typed(kind), outage)
            .await
            .unwrap_err();
        assert!(
            matches!(refused, JournalError::SinkUnavailable),
            "{kind}: {refused:?}"
        );
    }
    commit(&store, application(), &typed("halt"), outage)
        .await
        .unwrap();
    assert_eq!(1, published(&owner).await.len(), "only the halt");
}

#[tokio::test]
async fn an_entry_type_is_taken_only_under_its_roles_key() {
    if !admitted("an_entry_type_is_taken_only_under_its_roles_key") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    for (key, kind) in [
        (privacy(), "halt_release"),
        (privacy(), "approval"),
        (signer(), "grant_enabled"),
        (application(), "fork_record"),
        (application(), "erasure_request"),
    ] {
        let refused = commit(&store, key, &typed(kind), UNREAD).await.unwrap_err();
        assert!(
            matches!(refused, JournalError::WrongRole { .. }),
            "{kind} under the {:?} key: {refused:?}",
            key.role
        );
    }
    let unknown = commit(&store, application(), &typed("test"), UNREAD)
        .await
        .unwrap_err();
    assert!(matches!(unknown, JournalError::UnknownType), "{unknown:?}");
}

#[tokio::test]
async fn the_check_tells_a_restore_from_a_consistent_store() {
    if !admitted("the_check_tells_a_restore_from_a_consistent_store") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let (_directory, sink) = sink();
    commit(&store, application(), &setting(1), UNREAD)
        .await
        .unwrap();
    let first = highest_after_publish(&store, &sink).await;
    commit(&store, application(), &setting(2), UNREAD)
        .await
        .unwrap();
    assert_eq!(
        Finding::Consistent,
        check(store.pool(), first, None).await.unwrap(),
        "a store ahead of the sink lost nothing"
    );
    let second = highest_after_publish(&store, &sink).await;
    assert_eq!(
        Finding::Consistent,
        check(store.pool(), second, None).await.unwrap()
    );

    run(
        &owner,
        "UPDATE journal_head SET cluster_timeline = cluster_timeline + 1",
    )
    .await
    .unwrap();
    assert!(
        matches!(
            check(store.pool(), second, None).await.unwrap(),
            Finding::Restore(Restore::NewTimeline { .. })
        ),
        "a new timeline"
    );
    run(
        &owner,
        "UPDATE journal_head SET cluster_timeline = cluster_timeline - 1, \
         cluster_system_identifier = cluster_system_identifier + 1",
    )
    .await
    .unwrap();
    assert!(
        matches!(
            check(store.pool(), second, None).await.unwrap(),
            Finding::Restore(Restore::NewCluster { .. })
        ),
        "a new cluster"
    );
    run(
        &owner,
        "UPDATE journal_head SET cluster_system_identifier = cluster_system_identifier - 1, \
         seq = 1, entry_hash = (SELECT entry_hash FROM journal_outbox WHERE seq = 1)",
    )
    .await
    .unwrap();
    assert_eq!(
        Finding::Restore(Restore::Behind { store: 1, sink: 2 }),
        check(store.pool(), second, None).await.unwrap(),
        "a snapshot that kept the identity and lost entry 2"
    );
    let view = SinkView {
        highest: second,
        writable: true,
    };
    let refused = commit(&store, application(), &setting(3), view)
        .await
        .unwrap_err();
    assert!(refused.is_restore(), "{refused:?}");
    let entered = enter_safe_mode(store.pool(), application(), second)
        .await
        .unwrap();
    assert_eq!(Some(3), entered, "allocated above the sink's highest");
    let (window_store, window_sink): (i64, i64) =
        sqlx::query_as("SELECT window_store_seq, window_sink_seq FROM safe_mode")
            .fetch_one(owner.pool())
            .await
            .unwrap();
    assert_eq!((1, 2), (window_store, window_sink), "the replay window");
    assert!(matches!(
        check(store.pool(), second, None).await.unwrap(),
        Finding::SafeMode(_)
    ));
}

pub(crate) async fn highest_after_publish(store: &Store, sink: &Sink) -> Option<SinkHead> {
    let run = publish(store.pool(), sink, POLICY).await.unwrap();
    assert_eq!(Outcome::Clean, run.outcome);
    run.highest
}

#[tokio::test]
async fn a_replay_applies_the_window_refuses_another_roles_key_and_a_classical_signature() {
    if !admitted("a_replay_applies_the_window_refuses_another_roles_key_and_a_classical_signature")
    {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let (_directory, sink) = sink();
    commit(&store, application(), &setting(1), UNREAD)
        .await
        .unwrap();
    let first = highest_after_publish(&store, &sink).await.unwrap();

    publish_lost_window(&sink, first.entry_hash).await;
    let view = SinkView {
        highest: highest(&sink).await,
        writable: true,
    };
    let behind = commit(&store, application(), &setting(9), view)
        .await
        .unwrap_err();
    assert!(
        matches!(behind, JournalError::Behind { store: 1, sink: 6 }),
        "{behind:?}"
    );
    enter_safe_mode(store.pool(), application(), view.highest)
        .await
        .unwrap();
    let pending = lift_safe_mode(store.pool(), application(), view, "operator", None)
        .await
        .unwrap_err();
    assert!(
        matches!(pending, JournalError::ReplayPending),
        "{pending:?}"
    );
    let refused = commit(&store, application(), &setting(9), view)
        .await
        .unwrap_err();
    assert!(matches!(refused, JournalError::SafeMode), "{refused:?}");
    commit(&store, application(), &typed("halt"), view)
        .await
        .expect("a halt is taken before the replay");

    let report = replayed(store.pool(), &sink).await.unwrap();
    assert_eq!(
        vec![
            (2, Replayed::Applied),
            (3, Replayed::Refused(Refusal::WrongRoleKey)),
            (4, Replayed::Refused(Refusal::EntryType)),
            (5, Replayed::Refused(Refusal::Signature)),
            (6, Replayed::Applied),
        ],
        report.entries
    );
    let proposers: Vec<String> = sqlx::query_scalar("SELECT proposer FROM setting ORDER BY id")
        .fetch_all(owner.pool())
        .await
        .unwrap();
    assert_eq!(
        vec!["a", "a2", "a6"],
        proposers,
        "the lost settings hold again"
    );
    // NOTE: docs/architecture.md section 25.1 step 1; a safe mode a restore entered lifts only after its epoch.
    ferrotask_store::restore::restore_anchor(
        owner.pool(),
        &sink,
        &crate::anchor::TestKey::new(),
        signer(),
        POLICY,
    )
    .await
    .unwrap();
    let view = SinkView {
        highest: highest(&sink).await,
        writable: true,
    };
    let lifted = lift_safe_mode(store.pool(), application(), view, "operator", None)
        .await
        .unwrap();
    let run = publish(store.pool(), &sink, POLICY).await.unwrap();
    assert_eq!(Outcome::Clean, run.outcome);
    assert_eq!(
        Some(lifted),
        run.appended.last().copied(),
        "the lift publishes"
    );
    assert_eq!(
        Finding::Consistent,
        check(store.pool(), run.highest, None).await.unwrap()
    );
    commit(
        &store,
        application(),
        &setting(10),
        SinkView {
            highest: run.highest,
            writable: true,
        },
    )
    .await
    .expect("a change after the lift chains on");
}

/// Appends to the sink the lost window of the replay case, entries 2 to 6
/// above `first`: two settings changes, a halt release and an approval
/// under the privacy key, and a classical signature.
async fn publish_lost_window(sink: &Sink, first: [u8; 32]) {
    let lost = [
        record(application(), "application", 2, None, &setting(2)),
        record(privacy(), "application", 3, None, &typed("halt_release")),
        record(privacy(), "privacy", 4, None, &typed("approval")),
        classical(5),
        record(application(), "application", 6, None, &setting(6)),
    ];
    let mut prev = first;
    for mut entry in lost {
        entry = rechain(&entry, prev);
        prev = entry.entry_hash;
        sink.append(&Record::Journal(entry)).await.unwrap();
    }
}

/// Returns `record` re-signed with `prev` as its previous hash, under the
/// same key and claimed role, or with its classical signature kept.
fn rechain(record: &JournalRecord, prev: [u8; 32]) -> JournalRecord {
    #[derive(serde::Deserialize)]
    struct Claim<'a> {
        signing_role: String,
        #[serde(borrow)]
        entry: &'a RawValue,
    }
    let claim: Claim<'_> = serde_json::from_slice(&record.entry).unwrap();
    let key = keys()
        .iter()
        .find(|key| key.fingerprint() == record.key_id)
        .unwrap();
    let mut chained = self::record(
        key,
        &claim.signing_role,
        record.seq,
        Some(prev),
        claim.entry,
    );
    if record.signature_algorithm == "classical" {
        chained.signature = classical_signature(&chained.entry);
    }
    chained
}

/// An application entry at `seq` whose signature is a v6 Ed25519 one: a
/// classical signature under a key that names the application's
/// fingerprint.
fn classical(seq: i64) -> JournalRecord {
    let mut entry = record(application(), "application", seq, None, &setting(5));
    entry.signature_algorithm = "classical".to_owned();
    entry
}

fn classical_signature(frame: &[u8]) -> Vec<u8> {
    let mut params = SecretKeyParamsBuilder::default();
    params
        .key_type(KeyType::Ed25519)
        .version(KeyVersion::V6)
        .can_sign(true)
        .primary_user_id("Classical <classical@ferrotask.invalid>".into());
    let key = params.build().unwrap().generate(OsRng).unwrap();
    let mut config = SignatureConfig::v6(
        OsRng,
        SignatureType::Binary,
        key.primary_key.algorithm(),
        HashAlgorithm::Sha256,
    )
    .unwrap();
    config.hashed_subpackets = vec![
        Subpacket::regular(SubpacketData::SignatureCreationTime(Timestamp::from_secs(
            1_765_324_800,
        )))
        .unwrap(),
    ];
    let signature = config
        .sign(&key.primary_key, &Password::empty(), frame)
        .unwrap();
    let mut packet = Vec::new();
    pgp::ser::Serialize::to_writer(&pgp::packet::Packet::from(signature), &mut packet).unwrap();
    packet
}

/// Commits entries 1 to 3 and publishes them, then has an unfenced old
/// primary publish its own entry 4 while the promoted standby commits
/// another 4, finds the fork and enters safe mode at 5; returns the
/// standby's entry 4.
async fn failover_fork(store: &Store, sink: &Sink) -> Appended {
    for n in 1..=3 {
        commit(store, application(), &setting(n), UNREAD)
            .await
            .unwrap();
    }
    let third = highest_after_publish(store, sink).await.unwrap();

    // The unfenced old primary publishes its own entry 4.
    let old_primary = record(
        application(),
        "application",
        4,
        Some(third.entry_hash),
        &setting(40),
    );
    sink.append(&Record::Journal(old_primary)).await.unwrap();
    // The promoted standby commits its own 4 and finds the fork.
    let standby = commit(store, application(), &setting(4), UNREAD)
        .await
        .unwrap();
    let run = publish(store.pool(), sink, POLICY).await.unwrap();
    assert_eq!(Outcome::Fork { seq: 4 }, run.outcome);
    let entered = enter_safe_mode(store.pool(), application(), run.highest)
        .await
        .unwrap();
    assert_eq!(Some(5), entered);
    standby
}

#[tokio::test]
async fn a_fork_stops_the_publisher_until_the_signer_resolves_it() {
    if !admitted("a_fork_stops_the_publisher_until_the_signer_resolves_it") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let signing = login_as(&postgres, &owner, "ferrotask_signer").await;
    let (_directory, sink) = sink();
    let standby = failover_fork(&store, &sink).await;
    for _ in 0..2 {
        let again = publish(store.pool(), &sink, POLICY).await.unwrap();
        assert_eq!(
            Outcome::Fork { seq: 4 },
            again.outcome,
            "no process resolves a fork by itself"
        );
    }
    assert!(
        current(store.pool(), ferrotask_store::page::Window::ALL)
            .await
            .unwrap()
            .iter()
            .any(|row| row.journal_seq == 4),
        "the standby's setting is in force before the resolution"
    );

    let resolved = resolve_fork(signing.pool(), &sink, signer(), POLICY)
        .await
        .unwrap();
    assert_eq!(4, resolved.fork_seq);
    assert_eq!(5, resolved.fork_record);
    assert_eq!(
        vec![(4, "setting"), (5, "safe_mode_entered")],
        resolved
            .superseded
            .iter()
            .map(|row| (row.seq, row.kind.as_str()))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        hex::encode(standby.entry_hash),
        resolved.superseded[0].entry_hash
    );
    assert_eq!(
        vec![5],
        resolved.published.appended,
        "the fork record publishes"
    );
    assert!(
        !current(store.pool(), ferrotask_store::page::Window::ALL)
            .await
            .unwrap()
            .iter()
            .any(|row| row.journal_seq == 4),
        "a row naming a superseded entry no longer takes effect"
    );

    let restore_report = ferrotask_store::recovery::report(store.pool())
        .await
        .unwrap()
        .expect("the fork record entered safe mode");
    assert_eq!(
        vec![
            (4, "application".to_owned(), 5),
            (5, "application".to_owned(), 5)
        ],
        restore_report
            .superseded
            .iter()
            .map(|row| (row.seq, row.role.clone(), row.fork_record))
            .collect::<Vec<_>>(),
        "the restore report lists every entry the fork record superseded"
    );

    let report = replayed(store.pool(), &sink).await.unwrap();
    assert_eq!(vec![(4, Replayed::Applied)], report.entries, "the sink's 4");
    assert_eq!(
        vec![
            (1, true, None),
            (2, true, None),
            (3, true, None),
            (4, true, None),
            (4, false, Some(5)),
            (5, true, None),
            (5, false, Some(5))
        ],
        published(&owner).await,
        "the replayed and the superseded row coexist at 4"
    );
    let view = SinkView {
        highest: highest(&sink).await,
        writable: true,
    };
    let lifted = lift_safe_mode(store.pool(), application(), view, "operator", None)
        .await
        .unwrap();
    let run = publish(store.pool(), &sink, POLICY).await.unwrap();
    assert_eq!(
        vec![lifted],
        run.appended,
        "the publisher resumes and the lift publishes"
    );

    later_fork_resolves(&owner, &store, &signing, &sink, run.highest).await;
}

/// A later fork resolves the same way: a second writer's live row at 7,
/// above `lifted`, the sink's highest entry.
async fn later_fork_resolves(
    owner: &Store,
    store: &Store,
    signing: &Store,
    sink: &Sink,
    lifted: Option<SinkHead>,
) {
    let lift = lifted.map(|head| head.entry_hash);
    run_owner_outbox_row(
        owner,
        7,
        &record(application(), "application", 7, lift, &setting(70)),
    )
    .await;
    sink.append(&Record::Journal(record(
        application(),
        "application",
        7,
        lift,
        &setting(71),
    )))
    .await
    .unwrap();
    let forked = publish(store.pool(), sink, POLICY).await.unwrap();
    assert_eq!(Outcome::Fork { seq: 7 }, forked.outcome);
    let again = resolve_fork(signing.pool(), sink, signer(), POLICY)
        .await
        .unwrap();
    assert_eq!(7, again.fork_seq);
}

/// Inserts `record` as a live outbox row through the owner, as a second
/// writer would have committed it.
async fn run_owner_outbox_row(owner: &Store, seq: i64, record: &JournalRecord) {
    sqlx::query(
        "INSERT INTO journal_outbox (seq, prev_hash, cluster_system_identifier, cluster_timeline, \
         signing_role, entry, signature, entry_hash, key_id, signature_algorithm, hash_algorithm) \
         VALUES ($1, $2, 7, 1, 'application', $3, $4, $5, $6, 'openpgp-v6-id30', 'sha-256')",
    )
    .bind(seq)
    .bind(record.prev_hash.map(|hash| hash.to_vec()))
    .bind(&record.entry)
    .bind(&record.signature)
    .bind(record.entry_hash.as_slice())
    .bind(record.key_id.as_slice())
    .execute(owner.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn a_second_fork_at_a_superseded_sequence_leaves_two_superseded_rows_and_one_live_row() {
    if !admitted(
        "a_second_fork_at_a_superseded_sequence_leaves_two_superseded_rows_and_one_live_row",
    ) {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let signing = login_as(&postgres, &owner, "ferrotask_signer").await;
    let (_directory, sink) = sink();
    commit(&store, application(), &setting(1), UNREAD)
        .await
        .unwrap();
    let first = highest_after_publish(&store, &sink).await.unwrap();
    let sinks_two = record(
        application(),
        "application",
        2,
        Some(first.entry_hash),
        &setting(20),
    );
    sink.append(&Record::Journal(sinks_two)).await.unwrap();

    commit(&store, application(), &setting(2), UNREAD)
        .await
        .unwrap();
    let first_fork = resolve_fork(signing.pool(), &sink, signer(), POLICY)
        .await
        .unwrap();
    assert_eq!((2, 3), (first_fork.fork_seq, first_fork.fork_record));
    // Before the replay, another writer commits a different live row at 2.
    run_owner_outbox_row(
        &owner,
        2,
        &record(
            application(),
            "application",
            2,
            Some(first.entry_hash),
            &setting(21),
        ),
    )
    .await;
    let second_fork = resolve_fork(signing.pool(), &sink, signer(), POLICY)
        .await
        .unwrap();
    assert_eq!(2, second_fork.fork_seq);
    replayed(store.pool(), &sink).await.unwrap();
    let at_two: Vec<(bool, Option<i64>)> = sqlx::query_as(
        "SELECT published_at IS NOT NULL, superseded_by FROM journal_outbox WHERE seq = 2 \
         ORDER BY superseded_by NULLS FIRST",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        vec![
            (true, None),
            (false, Some(first_fork.fork_record)),
            (false, Some(second_fork.fork_record)),
        ],
        at_two,
        "one live row and two superseded rows at 2"
    );
}

/// The parts of a state checkpoint the segment case reads.
#[derive(serde::Deserialize)]
struct Checkpoint {
    approvals: Vec<InForce>,
    settings: Vec<InForce>,
}

/// One row in force with the sequence of the entry that set it.
#[derive(serde::Deserialize)]
struct InForce {
    seq: i64,
    row: StateRow,
}

/// The state column of a restated row.
#[derive(serde::Deserialize)]
struct StateRow {
    state: Option<String>,
}

#[tokio::test]
async fn segments_expire_oldest_first_and_the_chain_verifies_from_the_oldest_anchor() {
    if !admitted("segments_expire_oldest_first_and_the_chain_verifies_from_the_oldest_anchor") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let signing = login_as(&postgres, &owner, "ferrotask_signer").await;
    let (directory, sink) = sink();
    let upload = commit(&store, application(), &typed("artefact_upload"), UNREAD)
        .await
        .unwrap();
    let approval = commit(&store, application(), &typed("approval"), UNREAD)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, \
         uploader, journal_entry) VALUES (decode(repeat('aa', 32), 'hex'), 'cds', 'g', '1', '\\x7b7d', \
         ARRAY['author'], 'uploader', $1)",
    )
    .bind(upload.entry_hash.as_slice())
    .execute(owner.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, \
         action_classes, template_hashes, journal_entry) VALUES (decode(repeat('aa', 32), 'hex'), \
         'approved', 'approver', 'clinical', 'safe', 'risk-1', '{}'::jsonb, ARRAY[]::bytea[], $1)",
    )
    .bind(approval.entry_hash.as_slice())
    .execute(owner.pool())
    .await
    .unwrap();
    publish(store.pool(), &sink, POLICY).await.unwrap();

    let mut views = Vec::new();
    for n in 0..3 {
        let view = SinkView {
            highest: highest(&sink).await,
            writable: true,
        };
        let anchored = anchor(signing.pool(), &sink, signer(), view, POLICY, None)
            .await
            .unwrap();
        assert_eq!(Outcome::Clean, anchored.published.outcome);
        views.push(anchored.anchor.seq);
        commit(
            &store,
            application(),
            &setting(n),
            SinkView {
                highest: highest(&sink).await,
                writable: true,
            },
        )
        .await
        .unwrap();
        publish(store.pool(), &sink, POLICY).await.unwrap();
    }
    let all = sink.records().await.unwrap().records;
    let whole = verify_chain(&all, &keyring()).unwrap();
    assert_eq!(1, whole.first_seq);

    let mut segments: Vec<_> = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    segments.sort();
    assert_eq!(4, segments.len(), "the first segment and one per anchor");

    // The oldest segment expires whole: the chain verifies from the
    // anchor that opens the oldest remaining one.
    std::fs::remove_file(&segments[0]).unwrap();
    let remaining = sink.records().await.unwrap().records;
    let verified = verify_chain(&remaining, &keyring()).unwrap();
    assert_eq!(
        views[0], verified.first_seq,
        "from the oldest remaining anchor"
    );
    let (_, state) = verified.checkpoint.expect("a state checkpoint remains");
    let state: Checkpoint = serde_json::from_str(state.get()).unwrap();
    assert_eq!(
        1,
        state.approvals.len(),
        "the approval older than the segment"
    );
    assert_eq!(approval.seq, state.approvals[0].seq);
    assert_eq!(Some("approved"), state.approvals[0].row.state.as_deref());
    assert!(!state.settings.is_empty(), "the settings in force");

    // A segment missing out of order fails.
    std::fs::remove_file(&segments[2]).unwrap();
    let broken = sink.records().await.unwrap().records;
    let refused = verify_chain(&broken, &keyring()).unwrap_err();
    assert!(
        matches!(
            refused,
            ChainError::Gap { .. } | ChainError::MissingSegment { .. }
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_signer_reads_the_restated_tables_and_writes_none() {
    if !admitted("the_signer_reads_the_restated_tables_and_writes_none") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let signing = login_as(&postgres, &owner, "ferrotask_signer").await;
    for table in ferrotask_store::journal::segment::restated_tables() {
        run(&signing, format!("SELECT * FROM {table}"))
            .await
            .unwrap();
        for statement in [
            format!("DELETE FROM {table}"),
            format!("UPDATE {table} SET journal_entry = journal_entry"),
        ] {
            let refused = run(&signing, statement.clone()).await.unwrap_err();
            assert_eq!("42501", crate::support::sqlstate(&refused), "{statement}");
        }
    }
    let error = run(
        &signing,
        "UPDATE journal_outbox SET published_at = now(), superseded_by = 1 WHERE false",
    )
    .await;
    assert!(error.is_ok(), "the signer sets both marks");
}

#[tokio::test]
async fn a_replay_applies_a_settings_seed_and_a_settings_migration() {
    if !admitted("a_replay_applies_a_settings_seed_and_a_settings_migration") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let (_directory, sink) = sink();
    commit(&store, application(), &setting(1), UNREAD)
        .await
        .unwrap();
    let first = highest_after_publish(&store, &sink).await.unwrap();
    let seed = RawValue::from_string(
        r#"{"type":"settings_seed","schema_version":1,"groups":[["journal",{"publish_interval_seconds":2}],["locale",{}]]}"#
            .to_owned(),
    )
    .unwrap();
    let migration = RawValue::from_string(
        r#"{"type":"settings_migration","group":"journal","from":1,"to":2,"value":{"publish_interval_seconds":3}}"#
            .to_owned(),
    )
    .unwrap();
    let seeded = record(
        application(),
        "application",
        2,
        Some(first.entry_hash),
        &seed,
    );
    let migrated_entry = record(
        application(),
        "application",
        3,
        Some(seeded.entry_hash),
        &migration,
    );
    sink.append(&Record::Journal(seeded)).await.unwrap();
    sink.append(&Record::Journal(migrated_entry)).await.unwrap();
    enter_safe_mode(store.pool(), application(), highest(&sink).await)
        .await
        .unwrap();

    let report = replayed(store.pool(), &sink).await.unwrap();
    assert_eq!(
        vec![(2, Replayed::Applied), (3, Replayed::Applied)],
        report.entries
    );
    let rows: Vec<(String, i32, String, Option<i64>, i64)> = sqlx::query_as(
        "SELECT setting_group, schema_version, value::text, replaces, journal_seq FROM setting \
         WHERE journal_seq > 1 ORDER BY id",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    let seeded_journal: i64 = sqlx::query_scalar(
        "SELECT id FROM setting WHERE setting_group = 'journal' AND journal_seq = 2",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        vec![
            (
                "journal".to_owned(),
                1,
                r#"{"publish_interval_seconds": 2}"#.to_owned(),
                None,
                2
            ),
            ("locale".to_owned(), 1, "{}".to_owned(), None, 2),
            (
                "journal".to_owned(),
                2,
                r#"{"publish_interval_seconds": 3}"#.to_owned(),
                Some(seeded_journal),
                3
            ),
        ],
        rows,
        "the seed's groups and the migration that replaces the seeded row"
    );
    let migrators: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT proposer FROM setting WHERE journal_seq > 1")
            .fetch_all(owner.pool())
            .await
            .unwrap();
    assert_eq!(
        vec![ferrotask_store::settings::MIGRATE.to_owned()],
        migrators
    );
}

/// Replays the window of `pool`'s safe mode from `sink` against a CDR that
/// serves no template.
async fn replayed(pool: &sqlx::PgPool, sink: &Sink) -> Result<Report, ReplayError> {
    replay(pool, sink, &keyring(), &crate::support::Served::default()).await
}
