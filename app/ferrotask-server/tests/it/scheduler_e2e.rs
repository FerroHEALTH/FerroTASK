// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The scheduler loop against PostgreSQL (sections 8.3, 8.5, 25.1, 25.10
//! and 25.11): each tick rereads the settings, runs the journal check and
//! fires due timers once across two replicas, holds them in safe mode and
//! under a halt, applies none without a service identity, and a stopped
//! loop claims nothing more. Each case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use ferrotask_server::scheduler::{Applied, AppliedError, Recorded, Scheduler, TimerEffect};
use ferrotask_server::settings::Group;
use ferrotask_server::settings::service::Committed;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::journal::check::Finding;
use ferrotask_store::scope::{self, NewScope, ScopeKind};
use ferrotask_store::store::Store;
use ferrotask_store::timer::{self, ClaimInstant, FireError, NewTimer};
use ferrotask_testkit::statements;
use jiff::{SignedDuration, Timestamp};
use sqlx::AssertSqlSafe;
use tokio::sync::watch;
use uuid::Uuid;

use crate::settings_e2e::{Stores, admin, admitted, seeded, service, version};

pub(crate) fn noon() -> Timestamp {
    "2027-01-04T12:00:00Z".parse().unwrap()
}

async fn sql(store: &Store, statement: String) {
    sqlx::raw_sql(AssertSqlSafe(statement))
        .execute(store.pool())
        .await
        .unwrap();
}

/// A work plan execution with a work plan scope, and `count` timers armed in it,
/// due a minute apart before noon.
pub(crate) async fn armed(stores: &Stores, count: i64) -> Uuid {
    let id: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(stores.owner.pool())
        .await
        .unwrap();
    sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256('{id}'::bytea), 'tp', 'plan', '1.0.0', '{id}'::bytea, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record) \
             VALUES ('{id}', sha256('{id}'::bytea), 'group', 'active', '{{}}')"
        ),
    )
    .await;
    let mut tx = stores.application.pool().begin().await.unwrap();
    let work_plan = scope::open(
        &mut tx,
        &NewScope {
            execution_id: id,
            kind: ScopeKind::WorkPlan,
            record: id,
            branch: None,
            enclosing: None,
        },
    )
    .await
    .unwrap();
    for n in 0..count {
        timer::arm(
            &mut tx,
            &NewTimer {
                execution_id: id,
                scope: work_plan,
                kind: "timeout",
                due_at: noon() - SignedDuration::from_mins(n + 1),
                rule: None,
                idempotency_key: &format!("{id}-{n}"),
            },
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    id
}

pub(crate) fn scheduler(stores: &Stores, claimant: &str) -> (Scheduler, Arc<SettingsCache>) {
    let cache = SettingsCache::new(stores.application.clone());
    let effect: Arc<dyn TimerEffect> = Arc::new(Recorded::new(claimant));
    let scheduler = Scheduler::new(
        stores.application.clone(),
        Arc::clone(&cache),
        stores.lane(&stores.application),
        claimant.to_owned(),
        effect,
    );
    (scheduler, cache)
}

#[tokio::test]
async fn two_replicas_ticking_fire_each_timer_once() {
    if !admitted("two_replicas_ticking_fire_each_timer_once") {
        return;
    }
    let stores = seeded().await;
    armed(&stores, 30).await;
    let (one, _) = scheduler(&stores, "replica-1");
    let (other, _) = scheduler(&stores, "replica-2");
    let (_stop, running) = watch::channel(false);
    let mut fired = Vec::new();
    loop {
        let (a, b) = tokio::join!(
            one.tick(ClaimInstant::At(noon()), &running),
            other.tick(ClaimInstant::At(noon()), &running)
        );
        if a.fired.is_empty() && b.fired.is_empty() {
            break;
        }
        fired.extend(a.fired.into_iter().chain(b.fired).map(|due| due.id));
    }
    let distinct: BTreeSet<_> = fired.iter().copied().collect();
    assert_eq!(30, fired.len(), "every timer fired");
    assert_eq!(30, distinct.len(), "none twice");
    let claimants: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT firing ->> 'claimant' FROM timer ORDER BY 1")
            .fetch_all(stores.owner.pool())
            .await
            .unwrap();
    assert!(
        claimants
            .iter()
            .all(|c| c == "replica-1" || c == "replica-2"),
        "{claimants:?}"
    );
}

#[tokio::test]
async fn each_tick_rereads_the_settings_and_runs_the_journal_check() {
    if !admitted("each_tick_rereads_the_settings_and_runs_the_journal_check") {
        return;
    }
    let stores = seeded().await;
    let (scheduler, cache) = scheduler(&stores, "replica");
    let (_stop, running) = watch::channel(false);
    let first = scheduler.tick(ClaimInstant::At(noon()), &running).await;
    let checked = first.check.unwrap();
    assert_eq!(
        Finding::Consistent,
        checked.finding,
        "the tick ran the check"
    );
    let before = cache.current().unwrap().groups().limits.per_cds_client;
    let service = service(&stores, false);
    let seeded = version(&stores.application, Group::Limits).await;
    let committed = service
        .propose(
            &admin("a1"),
            Group::Limits,
            seeded,
            r#"{"per_cds_client":3,"per_api_client":3}"#,
        )
        .await
        .unwrap();
    assert!(
        matches!(committed, Committed::Approved { .. }),
        "{committed:?}"
    );
    assert_eq!(
        before,
        cache.current().unwrap().groups().limits.per_cds_client,
        "nothing follows the channel, so only the tick reads the change"
    );
    scheduler.tick(ClaimInstant::At(noon()), &running).await;
    assert_eq!(3, cache.current().unwrap().groups().limits.per_cds_client);
}

#[tokio::test]
async fn no_timer_fires_on_a_tick_in_safe_mode_or_under_a_halt() {
    if !admitted("no_timer_fires_on_a_tick_in_safe_mode_or_under_a_halt") {
        return;
    }
    let stores = seeded().await;
    armed(&stores, 2).await;
    let (scheduler, _) = scheduler(&stores, "replica");
    let (_stop, running) = watch::channel(false);
    sql(
        &stores.owner,
        "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
         VALUES ('global', NULL, true, 'approver', 'recall', decode(repeat('b1', 32), 'hex'))"
            .to_owned(),
    )
    .await;
    let halted = scheduler.tick(ClaimInstant::At(noon()), &running).await;
    assert!(halted.fired.is_empty(), "the global halt holds every timer");
    sql(
        &stores.owner,
        "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
         VALUES ('global', NULL, false, 'approver', 'released', decode(repeat('b2', 32), 'hex')); \
         INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq, \
         entered_by) VALUES ('entered', 1, decode(repeat('a1', 32), 'hex'), 0, 0, 'replica')"
            .to_owned(),
    )
    .await;
    let safe = scheduler.tick(ClaimInstant::At(noon()), &running).await;
    assert!(safe.fired.is_empty(), "safe mode holds every timer");
}

#[tokio::test]
async fn a_stopped_scheduler_claims_nothing_more_and_returns() {
    if !admitted("a_stopped_scheduler_claims_nothing_more_and_returns") {
        return;
    }
    let stores = seeded().await;
    armed(&stores, 3).await;
    let (scheduler, _) = scheduler(&stores, "replica");
    let (stop, stopping) = watch::channel(false);
    stop.send(true).unwrap();
    let stopped = scheduler.tick(ClaimInstant::At(noon()), &stopping).await;
    assert!(
        stopped.fired.is_empty(),
        "a tick after the stop claims nothing"
    );
    tokio::time::timeout(Duration::from_secs(30), scheduler.run(stopping))
        .await
        .expect("the stopped loop returns");
    let fired: i64 = sqlx::query_scalar("SELECT count(*) FROM timer WHERE fired_at IS NOT NULL")
        .fetch_one(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(0, fired);
}

#[tokio::test]
async fn a_scheduler_without_a_service_identity_applies_no_timer() {
    if !admitted("a_scheduler_without_a_service_identity_applies_no_timer") {
        return;
    }
    let stores = seeded().await;
    armed(&stores, 1).await;
    let cache = SettingsCache::new(stores.application.clone());
    let scheduler = Scheduler::new(
        stores.application.clone(),
        cache,
        stores.lane(&stores.application),
        "replica".to_owned(),
        Arc::new(Applied::new("replica", None, None)),
    );
    let (_stop, running) = watch::channel(false);
    let tick = scheduler.tick(ClaimInstant::At(noon()), &running).await;
    assert_eq!(
        0,
        tick.fired.len(),
        "the refused timer is not reported fired"
    );
    let Some(FireError::Effect(refused)) = tick.stopped else {
        panic!("the effect is refused: {:?}", tick.stopped);
    };
    assert!(
        matches!(
            refused.0.downcast_ref::<AppliedError>(),
            Some(AppliedError::NoServiceIdentity)
        ),
        "{refused:?}"
    );
    let fired: i64 = sqlx::query_scalar("SELECT count(*) FROM timer WHERE fired_at IS NOT NULL")
        .fetch_one(stores.owner.pool())
        .await
        .unwrap();
    assert_eq!(0, fired, "the refused timer stays for a later tick");
}

#[tokio::test]
async fn a_tick_that_fires_64_timers_stays_within_its_statements() {
    if !admitted("a_tick_that_fires_64_timers_stays_within_its_statements") {
        return;
    }
    let stores = seeded().await;
    armed(&stores, 64).await;
    let (scheduler, _) = scheduler(&stores, "replica-1");
    let (_stop, running) = watch::channel(false);
    statements::reset(stores.owner.pool()).await.unwrap();
    let ticked = scheduler.tick(ClaimInstant::At(noon()), &running).await;
    let counted = statements::count(stores.owner.pool(), "task_app")
        .await
        .unwrap();
    assert_eq!(64, ticked.fired.len(), "one tick fires every due timer");
    statements::within("scheduler_tick_64", counted).unwrap();
}
