// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A fork that stops the publisher, its resolution by the signer, and a second fork at a superseded sequence.

use super::*;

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
        current(store.pool())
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
        !current(store.pool())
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
