// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The time of an entry's change inside its signed frame: every entry type
//! carries it, and the verification, the chain and the replay refuse an
//! entry without it or with it in another form.

use ferrotask_store::journal::EntryType;
use ferrotask_store::journal::made_at::MadeAt;
use ferrotask_store::journal::replay::{Below, verify};

use super::*;

/// The `made_at` members a frame may not carry: none at all, and the
/// instant of [`MADE_AT`] in other spellings.
const UNTIMED: [&str; 4] = [
    "",
    r#""made_at":"2025-12-10T00:00:00Z","#,
    r#""made_at":"2025-12-10T01:00:00.000000+01:00","#,
    r#""made_at":1765324800000000,"#,
];

#[test]
fn a_verified_entry_reads_the_time_of_its_change() {
    let verified = verify(
        &record(application(), "application", 1, None, &setting(1)),
        Below::First,
        &keyring(),
    )
    .unwrap();
    assert_eq!("2025-12-10T00:00:00.000000Z", verified.made_at.to_string());
}

#[test]
fn an_entry_without_the_time_of_its_change_in_its_one_form_is_refused() {
    for made_at in UNTIMED {
        let untimed = timed_record(application(), "application", 1, None, made_at, &setting(1));
        assert_eq!(
            Refusal::Frame,
            verify(&untimed, Below::First, &keyring()).unwrap_err(),
            "{made_at}"
        );
    }
}

#[test]
fn a_chain_with_an_entry_without_its_time_does_not_verify() {
    let first = record(application(), "application", 1, None, &setting(1));
    for made_at in UNTIMED {
        let untimed = timed_record(
            application(),
            "application",
            2,
            Some(first.entry_hash),
            made_at,
            &setting(2),
        );
        let records = [Record::Journal(first.clone()), Record::Journal(untimed)];
        assert_eq!(
            ChainError::Refused {
                seq: 2,
                refusal: Refusal::Frame,
            },
            verify_chain(&records, &keyring()).unwrap_err(),
            "{made_at}"
        );
    }
}

#[tokio::test]
async fn a_replay_refuses_an_entry_without_the_time_of_its_change() {
    if !admitted("a_replay_refuses_an_entry_without_the_time_of_its_change") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let (_directory, sink) = sink();
    commit(&store, application(), &setting(1), UNREAD)
        .await
        .unwrap();
    let first = highest_after_publish(&store, &sink).await.unwrap();
    let untimed = timed_record(
        application(),
        "application",
        2,
        Some(first.entry_hash),
        "",
        &setting(2),
    );
    sink.append(&Record::Journal(untimed)).await.unwrap();
    enter_safe_mode(store.pool(), application(), highest(&sink).await)
        .await
        .unwrap();
    let report = replayed(store.pool(), &sink).await.unwrap();
    assert_eq!(vec![(2, Replayed::Refused(Refusal::Frame))], report.entries);
    let proposers: Vec<String> = sqlx::query_scalar("SELECT proposer FROM setting ORDER BY id")
        .fetch_all(owner.pool())
        .await
        .unwrap();
    assert_eq!(vec!["a"], proposers, "the untimed change is not applied");
}

/// The members of a stored frame the time case reads.
#[derive(serde::Deserialize)]
struct Stamped {
    made_at: MadeAt,
    entry: Typed,
}

#[derive(serde::Deserialize)]
struct Typed {
    #[serde(rename = "type")]
    kind: String,
}

/// Returns the database clock, in microseconds.
async fn database_clock(store: &Store) -> MadeAt {
    let micros: i64 =
        sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
            .fetch_one(store.pool())
            .await
            .unwrap();
    MadeAt::from_microsecond(micros).unwrap()
}

#[tokio::test]
async fn every_entry_type_carries_the_database_clocks_time_of_its_change() {
    if !admitted("every_entry_type_carries_the_database_clocks_time_of_its_change") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let before = database_clock(&owner).await;
    for kind in EntryType::ALL {
        if kind == EntryType::SafeModeLifted {
            continue;
        }
        let key = keys().iter().find(|key| key.role == kind.role()).unwrap();
        commit(&owner, key, &typed(kind.name()), UNREAD)
            .await
            .unwrap_or_else(|error| panic!("{kind:?}: {error:?}"));
    }
    // NOTE: docs/architecture.md section 25.1; a lift is taken only in safe mode, here one with an empty window.
    run(
        &owner,
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq, \
         entered_by) SELECT 'entered', seq, entry_hash, seq, seq, 'fork_record' FROM journal_head",
    )
    .await
    .unwrap();
    commit(
        &owner,
        application(),
        &typed(EntryType::SafeModeLifted.name()),
        UNREAD,
    )
    .await
    .unwrap();
    let after = database_clock(&owner).await;

    let frames: Vec<Vec<u8>> = sqlx::query_scalar("SELECT entry FROM journal_outbox ORDER BY seq")
        .fetch_all(owner.pool())
        .await
        .unwrap();
    let stamped: Vec<Stamped> = frames
        .iter()
        .map(|frame| serde_json::from_slice(frame).unwrap())
        .collect();
    let mut kinds: Vec<&str> = stamped
        .iter()
        .map(|frame| frame.entry.kind.as_str())
        .collect();
    kinds.sort_unstable();
    let mut every: Vec<&str> = EntryType::ALL.iter().map(|kind| kind.name()).collect();
    every.sort_unstable();
    assert_eq!(every, kinds, "one entry of every type");
    for frame in &stamped {
        assert!(
            before <= frame.made_at && frame.made_at <= after,
            "{} at {} lies between {before} and {after}",
            frame.entry.kind,
            frame.made_at
        );
    }
    assert!(
        stamped
            .windows(2)
            .all(|pair| pair[0].made_at <= pair[1].made_at),
        "the times follow the sequence"
    );
}
