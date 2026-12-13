// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The check that tells a restore from a consistent store.

use super::*;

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
