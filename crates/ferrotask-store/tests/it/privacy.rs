// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The privacy role's journal entries: each erasure request, confirmation
//! and dismissal committed under the privacy journal key in its own
//! transaction, naming the random key id and no EHR-derived value; refused
//! under another key and during a sink outage; and the completion of
//! `erasure replay` taken in safe mode only once the replay is complete.

use ferrotask_store::journal::{JournalError, SinkHead, SinkView, enter_safe_mode};
use ferrotask_store::privacy::{
    Decision, Journal, Origin, PrivacyError, decide, replay_complete, request,
};
use ferrotask_store::store::Store;
use uuid::Uuid;

use crate::journal_sink::{UNREAD, application, privacy};
use crate::support::{admitted, login_as, migrated, run};

const KEY: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00aa);

fn journal(view: SinkView) -> Journal<'static> {
    Journal {
        signer: privacy(),
        view,
    }
}

/// Raises one undecided candidate for [`KEY`] and returns its id.
async fn candidate(owner: &Store) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO erasure_candidate (key_id, existence) VALUES ($1, 'unknown') RETURNING candidate_id",
    )
    .bind(KEY)
    .fetch_one(owner.pool())
    .await
    .unwrap()
}

type Entry = (String, String);

/// Every outbox row's signing role and entry text, in sequence order.
async fn entries(owner: &Store) -> Vec<Entry> {
    sqlx::query_as(
        "SELECT signing_role, convert_from(entry, 'UTF8') FROM journal_outbox ORDER BY seq",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap()
}

/// Commits `decision` on `candidate_id` in a transaction of its own.
async fn decide_one(store: &Store, candidate_id: i64, decision: Decision<'_>) {
    let mut tx = store.pool().begin().await.unwrap();
    decide(
        &mut tx,
        journal(UNREAD),
        candidate_id,
        "privacy-officer",
        decision,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn each_request_confirmation_and_dismissal_commits_its_privacy_entry() {
    if !admitted("each_request_confirmation_and_dismissal_commits_its_privacy_entry") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_privacy").await;

    let mut tx = store.pool().begin().await.unwrap();
    request(&mut tx, journal(UNREAD), KEY, Origin::PrivacyRequest)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let confirmed = candidate(&owner).await;
    decide_one(
        &store,
        confirmed,
        Decision::Confirmed {
            cdr_reference: "req-1",
        },
    )
    .await;

    let dismissed = candidate(&owner).await;
    decide_one(
        &store,
        dismissed,
        Decision::Dismissed {
            reason: "the EHR exists on the CDR",
        },
    )
    .await;

    let mut tx = store.pool().begin().await.unwrap();
    let decided_twice = decide(
        &mut tx,
        journal(UNREAD),
        dismissed,
        "privacy-officer",
        Decision::Dismissed { reason: "again" },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(decided_twice, PrivacyError::NoCandidate),
        "{decided_twice:?}"
    );
    drop(tx);

    let written = entries(&owner).await;
    assert_eq!(3, written.len(), "one entry per change");
    for (role, entry) in &written {
        assert_eq!("privacy", role, "{entry}");
        assert!(
            entry.contains(&KEY.to_string()),
            "names the key id: {entry}"
        );
    }
    let kinds: Vec<bool> = [
        "\"type\":\"erasure_request\"",
        "\"type\":\"candidate_confirmed\"",
        "\"type\":\"candidate_dismissed\"",
    ]
    .iter()
    .zip(&written)
    .map(|(kind, (_, entry))| entry.contains(kind))
    .collect();
    assert_eq!(vec![true; 3], kinds, "{written:?}");

    let queued: Vec<(String, Vec<u8>)> =
        sqlx::query_as("SELECT origin, journal_entry FROM erasure_request ORDER BY request_id")
            .fetch_all(owner.pool())
            .await
            .unwrap();
    assert_eq!(
        vec!["privacy_request", "confirmed_candidate"],
        queued
            .iter()
            .map(|(origin, _)| origin.as_str())
            .collect::<Vec<_>>(),
        "a request and a confirmation queue an erasure; a dismissal does not"
    );
    let named: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM erasure_request r JOIN journal_outbox o ON o.entry_hash = r.journal_entry",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(2, named, "each queued request names its entry");
    let decisions: Vec<(String, bool)> = sqlx::query_as(
        "SELECT decision, decision_journal_entry IN (SELECT entry_hash FROM journal_outbox) \
         FROM erasure_candidate ORDER BY candidate_id",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        vec![
            ("confirmed".to_owned(), true),
            ("dismissed".to_owned(), true)
        ],
        decisions
    );
}

#[tokio::test]
async fn a_privacy_change_is_refused_under_another_key_and_during_a_sink_outage() {
    if !admitted("a_privacy_change_is_refused_under_another_key_and_during_a_sink_outage") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let mut tx = store.pool().begin().await.unwrap();
    let wrong = request(
        &mut tx,
        Journal {
            signer: application(),
            view: UNREAD,
        },
        KEY,
        Origin::PrivacyRequest,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(wrong, PrivacyError::Journal(JournalError::WrongRole { .. })),
        "{wrong:?}"
    );
    drop(tx);
    let outage = SinkView {
        highest: None,
        writable: false,
    };
    let mut tx = store.pool().begin().await.unwrap();
    let refused = request(&mut tx, journal(outage), KEY, Origin::PrivacyRequest)
        .await
        .unwrap_err();
    assert!(
        matches!(
            refused,
            PrivacyError::Journal(JournalError::SinkUnavailable)
        ),
        "{refused:?}"
    );
    drop(tx);
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM erasure_request")
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert_eq!(0, queued, "nothing committed");
    assert!(entries(&owner).await.is_empty(), "no entry");
}

#[tokio::test]
async fn erasure_replay_completes_in_safe_mode_only_once_the_journal_is_replayed() {
    if !admitted("erasure_replay_completes_in_safe_mode_only_once_the_journal_is_replayed") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application_store = login_as(&postgres, &owner, "ferrotask_application").await;
    let store = login_as(&postgres, &owner, "ferrotask_privacy").await;
    // The sink holds an entry the store lacks: the replay window is open.
    let behind = SinkHead {
        seq: 3,
        entry_hash: [0x11; 32],
    };
    enter_safe_mode(application_store.pool(), application(), Some(behind))
        .await
        .unwrap();
    let view = SinkView {
        highest: Some(behind),
        writable: true,
    };
    let mut tx = store.pool().begin().await.unwrap();
    let refused = replay_complete(&mut tx, journal(view), 1, 0)
        .await
        .unwrap_err();
    assert!(
        matches!(refused, PrivacyError::Journal(JournalError::SafeMode)),
        "step 3 waits for step 2: {refused:?}"
    );
    drop(tx);

    // The window replayed, here by a refusal of each entry, step 3 runs.
    run(
        &owner,
        "INSERT INTO journal_refused (safe_mode_id, seq, reason) \
         SELECT safe_mode_id, s, 'signature' FROM safe_mode, generate_series(1, 3) AS s",
    )
    .await
    .unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    replay_complete(&mut tx, journal(view), 1, 0)
        .await
        .expect("the completion of erasure replay once the journal is replayed");
    tx.commit().await.unwrap();
    let last = entries(&owner).await.pop().unwrap();
    assert_eq!("privacy", last.0);
    assert!(
        last.1.contains("\"type\":\"erasure_replay_complete\""),
        "{}",
        last.1
    );
}
