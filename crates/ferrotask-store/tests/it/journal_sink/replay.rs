// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The replay of a lost window, with its refusals of another role's key and a classical signature.

use ferrotask_store::journal::gap::accept_gap;
use ferrotask_testkit::containers::Postgres;

use super::*;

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
    let pending = lift(&store, &sink).await.unwrap_err();
    assert!(
        matches!(pending, LiftError::Journal(JournalError::ReplayPending)),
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
    accept_the_refused(&postgres, &owner, &store, &sink).await;
    let lifted = lift(&store, &sink).await.unwrap();
    let run = publish(store.pool(), &sink, POLICY).await.unwrap();
    assert_eq!(Outcome::Clean, run.outcome);
    assert_eq!(
        Some(lifted.seq),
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

/// Accepts by name the three entries the replay refused, which hold the lift
/// back until then.
async fn accept_the_refused(postgres: &Postgres, owner: &Store, store: &Store, sink: &Sink) {
    let refused = lift(store, sink).await.unwrap_err();
    assert!(
        matches!(
            refused,
            LiftError::Chain(ChainError::Refused {
                seq: 3,
                refusal: Refusal::WrongRoleKey
            })
        ),
        "nothing says what an entry that does not verify holds: {refused:?}"
    );
    let signing = login_as(postgres, owner, "ferrotask_signer").await;
    accept_gap(
        signing.pool(),
        sink,
        &keyring(),
        signer(),
        POLICY,
        ("officer-1", "read by hand"),
    )
    .await
    .unwrap();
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
