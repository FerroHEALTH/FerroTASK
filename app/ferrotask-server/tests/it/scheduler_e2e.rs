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
use ferrotask_store::journal::check::Finding;
use ferrotask_store::scope::{self, NewScope, ScopeKind};
use ferrotask_store::store::Store;
use ferrotask_store::timer::{self, ClaimInstant, FireError, NewTimer};
use ferrotask_testkit::statements;
use jiff::{SignedDuration, Timestamp};
use sqlx::AssertSqlSafe;
use tokio::sync::watch;
use uuid::Uuid;

use crate::settings_e2e::{Stores, admitted, seeded};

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
    let dues = (0..count).map(|n| noon() - SignedDuration::from_mins(n + 1));
    arm(stores, dues.collect()).await
}

/// A work plan execution with a work plan scope, and a timer armed in it
/// due at each of `dues`.
async fn arm(stores: &Stores, dues: Vec<Timestamp>) -> Uuid {
    let id: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(stores.owner.pool())
        .await
        .unwrap();
    sql(
        &stores.owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256('{id}'::bytea), 'tp', 'plan', '1.0.0', '{id}'::bytea, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             {deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, {deployed_columns}) \
             VALUES ('{id}', sha256('{id}'::bytea), 'group', 'active', '{{}}', {deployed_values})", deploy = crate::support::DEPLOY, deployed_columns = crate::support::DEPLOYED_COLUMNS, deployed_values = crate::support::DEPLOYED_VALUES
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
    for (n, due_at) in dues.into_iter().enumerate() {
        timer::arm(
            &mut tx,
            &NewTimer {
                execution_id: id,
                scope: work_plan,
                kind: "timeout",
                due_at,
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

pub(crate) fn scheduler(stores: &Stores, claimant: &str) -> Scheduler {
    let effect: Arc<dyn TimerEffect> = Arc::new(Recorded::new(claimant));
    Scheduler::new(
        stores.application.clone(),
        stores.lane(&stores.application),
        claimant.to_owned(),
        effect,
    )
}

#[tokio::test]
async fn two_replicas_ticking_fire_each_timer_once() {
    if !admitted("two_replicas_ticking_fire_each_timer_once") {
        return;
    }
    let stores = seeded().await;
    armed(&stores, 30).await;
    let one = scheduler(&stores, "replica-1");
    let other = scheduler(&stores, "replica-2");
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
async fn each_tick_runs_the_journal_check() {
    if !admitted("each_tick_runs_the_journal_check") {
        return;
    }
    let stores = seeded().await;
    let scheduler = scheduler(&stores, "replica");
    let (_stop, running) = watch::channel(false);
    let first = scheduler.tick(ClaimInstant::At(noon()), &running).await;
    assert_eq!(
        Finding::Consistent,
        first.check.unwrap().finding,
        "the tick ran the check"
    );
}

/// The database clock.
async fn database_now(store: &Store) -> Timestamp {
    ferrotask_store::clock::now(store.pool()).await.unwrap()
}

/// When the timers of `execution` fired, in due order; `None` for one
/// that has not.
async fn fired_at(store: &Store, execution: Uuid) -> Vec<Option<Timestamp>> {
    let rows: Vec<Option<i64>> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM fired_at) * 1000000)::bigint FROM timer \
         WHERE execution_id = $1 ORDER BY due_at",
    )
    .bind(execution)
    .fetch_all(store.pool())
    .await
    .unwrap();
    rows.into_iter()
        .map(|micros| micros.map(|micros| Timestamp::from_microsecond(micros).unwrap()))
        .collect()
}

/// Waits until every timer of `execution` fired, at most `bound`.
async fn all_fired(store: &Store, execution: Uuid, bound: Duration) -> Vec<Timestamp> {
    let deadline = std::time::Instant::now() + bound;
    loop {
        let fired = fired_at(store, execution).await;
        if fired.iter().all(Option::is_some) {
            return fired.into_iter().flatten().collect();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the timers fired within {bound:?}: {fired:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_timer_armed_while_the_scheduler_rests_fires_when_due() {
    if !admitted("a_timer_armed_while_the_scheduler_rests_fires_when_due") {
        return;
    }
    let stores = seeded().await;
    let (stop, running) = watch::channel(false);
    let looping = tokio::spawn(scheduler(&stores, "replica").run(
        crate::support::read_settings(&stores.application).await,
        running,
    ));
    // NOTE: no specification governs this: our own design; with nothing armed the loop rests for its longest sleep, a minute, unless the arm wakes it.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let due = database_now(&stores.owner).await + SignedDuration::from_secs(3);
    let execution = arm(&stores, vec![due]).await;
    let fired = all_fired(&stores.owner, execution, Duration::from_secs(10)).await;
    let late = fired[0].duration_since(due);
    assert!(
        late >= SignedDuration::ZERO && late < SignedDuration::from_secs(2),
        "the timer fired {late} after it fell due"
    );
    stop.send(true).unwrap();
    looping.await.unwrap();
}

#[tokio::test]
async fn a_halt_set_on_another_connection_holds_the_next_claim_and_its_release_wakes_the_loop() {
    if !admitted(
        "a_halt_set_on_another_connection_holds_the_next_claim_and_its_release_wakes_the_loop",
    ) {
        return;
    }
    let stores = seeded().await;
    let (stop, running) = watch::channel(false);
    let looping = tokio::spawn(scheduler(&stores, "replica").run(
        crate::support::read_settings(&stores.application).await,
        running,
    ));
    tokio::time::sleep(Duration::from_secs(1)).await;
    sql(
        &stores.owner,
        "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
         VALUES ('global', NULL, true, 'approver', 'recall', decode(repeat('c1', 32), 'hex'))"
            .to_owned(),
    )
    .await;
    let due = database_now(&stores.owner).await;
    let execution = arm(&stores, vec![due]).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        vec![None],
        fired_at(&stores.owner, execution).await,
        "the halt holds the timer"
    );
    sql(
        &stores.owner,
        "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
         VALUES ('global', NULL, false, 'approver', 'released', decode(repeat('c2', 32), 'hex'))"
            .to_owned(),
    )
    .await;
    let released = database_now(&stores.owner).await;
    let fired = all_fired(&stores.owner, execution, Duration::from_secs(10)).await;
    assert!(
        fired[0].duration_since(released) < SignedDuration::from_secs(1),
        "the release wakes the loop, which fires the timer at once"
    );
    stop.send(true).unwrap();
    looping.await.unwrap();
}

#[tokio::test]
async fn no_timer_fires_on_a_tick_in_safe_mode_or_under_a_halt() {
    if !admitted("no_timer_fires_on_a_tick_in_safe_mode_or_under_a_halt") {
        return;
    }
    let stores = seeded().await;
    armed(&stores, 2).await;
    let scheduler = scheduler(&stores, "replica");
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
    let scheduler = scheduler(&stores, "replica");
    let (stop, stopping) = watch::channel(false);
    stop.send(true).unwrap();
    let stopped = scheduler.tick(ClaimInstant::At(noon()), &stopping).await;
    assert!(
        stopped.fired.is_empty(),
        "a tick after the stop claims nothing"
    );
    tokio::time::timeout(
        Duration::from_secs(30),
        scheduler.run(
            crate::support::read_settings(&stores.application).await,
            stopping,
        ),
    )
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
    let scheduler = Scheduler::new(
        stores.application.clone(),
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
    let scheduler = scheduler(&stores, "replica-1");
    let (_stop, running) = watch::channel(false);
    statements::reset(stores.owner.pool()).await.unwrap();
    let ticked = scheduler.tick(ClaimInstant::At(noon()), &running).await;
    let counted = statements::count(stores.owner.pool(), "task_app")
        .await
        .unwrap();
    assert_eq!(64, ticked.fired.len(), "one tick fires every due timer");
    statements::within("scheduler_tick_64", counted).unwrap();
}
