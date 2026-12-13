// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reload on every replica, and an acting transaction that reads the row.

use super::*;

/// Waits until `cache` holds a snapshot at `version` or later, on the
/// cache's own signal, bounded so a missed notification fails the case.
async fn reaches(cache: &SettingsCache, version: i64) {
    tokio::time::timeout(Duration::from_secs(30), cache.reached(version))
        .await
        .unwrap_or_else(|_elapsed| panic!("the replica reads version {version}"));
}

#[tokio::test]
async fn two_replicas_follow_one_change_and_an_acting_transaction_reads_the_row() {
    if !admitted("two_replicas_follow_one_change_and_an_acting_transaction_reads_the_row") {
        return;
    }
    let stores = stores().await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    let service = service(&stores, true);
    let replicas = [
        SettingsCache::new(stores.application.clone()),
        SettingsCache::new(stores.application.clone()),
    ];
    let followers: Vec<_> = replicas
        .iter()
        .map(|cache| {
            let cache = Arc::clone(cache);
            tokio::spawn(cache.follow(Duration::from_secs(3600)))
        })
        .collect();
    for cache in &replicas {
        tokio::time::timeout(Duration::from_secs(30), cache.listening())
            .await
            .expect("the replica listens before the change commits");
    }
    let seeded = version(&stores.application, Group::Automation).await;
    let Committed::Proposed { proposal } = service
        .propose(
            &admin("a1"),
            Group::Automation,
            seeded,
            r#"{"unattended_clinical":true}"#,
        )
        .await
        .unwrap()
    else {
        panic!("a proposal");
    };
    let Committed::Approved { version: on } = service
        .approve(&Person::new("c1", [Role::ClinicalApprover]), proposal)
        .await
        .unwrap()
    else {
        panic!("approved");
    };
    for cache in &replicas {
        reaches(cache, on).await;
        assert!(
            cache
                .current()
                .unwrap()
                .groups()
                .automation
                .unattended_clinical,
            "A2b on in every replica"
        );
    }
    let Committed::Approved { version: off } = service
        .propose(
            &admin("a1"),
            Group::Automation,
            on,
            r#"{"unattended_clinical":false}"#,
        )
        .await
        .unwrap()
    else {
        panic!("off at once");
    };
    let mut acting = stores.application.pool().begin().await.unwrap();
    let row = current_in(&mut acting, "automation")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        off, row.id,
        "the acting transaction reads the committed row, not a snapshot"
    );
    assert!(row.value.contains("false"), "so the next A2b action stops");
    for cache in &replicas {
        reaches(cache, off).await;
        assert!(
            !cache
                .current()
                .unwrap()
                .groups()
                .automation
                .unattended_clinical,
            "A2b off in every replica"
        );
    }
    for follower in followers {
        follower.abort();
    }
}
