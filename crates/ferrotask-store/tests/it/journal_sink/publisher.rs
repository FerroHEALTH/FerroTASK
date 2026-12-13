// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The publisher's order, its mark of a held entry, its stop at a fork, the outage that takes only a halt, and the roles' keys.

use super::*;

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
