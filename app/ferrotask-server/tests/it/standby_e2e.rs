// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The restore drill's promoted standby (`docs/architecture.md` sections
//! 8.5 and 25.1, "Safe mode"): a streaming standby of the store promoted
//! under two running replicas starts a new timeline, the replica whose
//! check finds it enters safe mode at once, the other follows at its next
//! tick, and no timer fires and every artefact stays halted after the change
//! was found, so no evaluation and no A2b commit runs. Each case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

use ferrotask_server::settings::migrate::run;
use ferrotask_store::halt;
use ferrotask_store::journal::check::{Finding, Restore};
use ferrotask_store::store::Store;
use ferrotask_store::timer::ClaimInstant;
use ferrotask_testkit::standby::standby_pair;
use jiff::SignedDuration;
use tokio::sync::watch;

use crate::scheduler_e2e::{armed, noon, scheduler};
use crate::settings_e2e::{Database, admitted, stores_on};

/// Whether every artefact is halted, read on a connection of `store`.
async fn all_halted(store: &Store) -> bool {
    let mut tx = store.pool().begin().await.unwrap();
    halt::in_force(&mut tx).await.unwrap().all()
}

async fn unfired(store: &Store) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM timer WHERE fired_at IS NULL AND disarmed_at IS NULL")
        .fetch_one(store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_standby_promoted_under_two_replicas_holds_both_in_safe_mode() {
    if !admitted("a_standby_promoted_under_two_replicas_holds_both_in_safe_mode") {
        return;
    }
    let stores = stores_on(Database::Pair(Box::new(standby_pair().await.unwrap()))).await;
    run(&stores.owner, &stores.lane(&stores.owner))
        .await
        .unwrap();
    armed(&stores, 3).await;
    let (finding, _) = scheduler(&stores, "replica-1");
    let (following, _) = scheduler(&stores, "replica-2");
    let (_stop, running) = watch::channel(false);
    let early = ClaimInstant::At(noon() - SignedDuration::from_hours(1));
    for replica in [&finding, &following] {
        let tick = replica.tick(early, &running).await;
        assert_eq!(Finding::Consistent, tick.check.unwrap().finding);
        assert!(tick.fired.is_empty(), "nothing is due yet");
    }

    let Database::Pair(pair) = &stores.postgres else {
        panic!("the case started a pair");
    };
    pair.promote().await.unwrap();

    let found = finding.tick(ClaimInstant::At(noon()), &running).await;
    let checked = found.check.unwrap();
    assert!(
        matches!(
            checked.finding,
            Finding::Restore(Restore::NewTimeline { .. })
        ),
        "the promotion is a new timeline: {:?}",
        checked.finding
    );
    assert!(
        checked.entered.is_some(),
        "the finding replica enters safe mode at once"
    );
    assert!(
        found.fired.is_empty(),
        "no timer fires after the change was found"
    );
    assert!(
        all_halted(&stores.application).await,
        "every artefact is halted"
    );

    let follows = following.tick(ClaimInstant::At(noon()), &running).await;
    assert!(
        matches!(follows.check.unwrap().finding, Finding::SafeMode(_)),
        "the other replica follows at its next tick"
    );
    assert!(follows.fired.is_empty(), "nor on the other replica");
    assert_eq!(3, unfired(&stores.owner).await, "every due timer is held");
}
