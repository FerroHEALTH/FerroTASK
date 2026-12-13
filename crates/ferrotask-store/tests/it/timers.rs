// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Scopes, durable timers and subscriptions (sections 7.5 and 8.3): each
//! timer takes effect exactly once across schedulers and restarts, a
//! disarmed timer never fires, and no arm outlives its scope.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

use ferrotask_store::scope::{self, Left, NewScope, ScopeError, ScopeId, ScopeKind};
use ferrotask_store::store::Store;
use ferrotask_store::timer::{
    self, BatchEffect, ClaimInstant, DueTimer, FireError, LocalRule, NewSubscription, NewTimer,
    TimerError,
};
use jiff::{SignedDuration, Timestamp};
use serde_json::value::RawValue;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::support::{self, admitted, login_as, migrated, run};

/// The instant the tests drive.
fn noon() -> Timestamp {
    "2027-01-04T12:00:00Z".parse().unwrap()
}

fn minutes(count: i64) -> SignedDuration {
    SignedDuration::from_mins(count)
}

/// A work plan execution of a fresh artefact, whose canonical bytes are its
/// execution id, as `store`.
async fn instance(store: &Store) -> Uuid {
    let id: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(store.pool())
        .await
        .unwrap();
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256('{id}'::bytea), 'tp', 'plan', '1.0.0', '{id}'::bytea, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')) \
             ON CONFLICT DO NOTHING; \
             INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record) \
             VALUES ('{id}', sha256('{id}'::bytea), 'group', 'active', '{{}}')"
        ),
    )
    .await
    .unwrap();
    id
}

/// The next record id `open` gives a scope; each test has its own database.
static NEXT_RECORD: AtomicU64 = AtomicU64::new(0x7100);

/// Opens a scope of `kind` for a record of its own; `label` names a branch
/// scope's branch.
async fn open(
    tx: &mut PgConnection,
    execution_id: Uuid,
    kind: ScopeKind,
    label: &str,
    enclosing: Option<ScopeId>,
) -> Result<ScopeId, ScopeError> {
    scope::open(
        tx,
        &NewScope {
            execution_id,
            kind,
            record: Uuid::from_u128(u128::from(NEXT_RECORD.fetch_add(1, Ordering::Relaxed))),
            branch: (kind == ScopeKind::Branch).then_some(label),
            enclosing,
        },
    )
    .await
}

/// A work plan scope with a task plan scope inside, committed.
async fn plan_scopes(pool: &PgPool, execution_id: Uuid) -> (ScopeId, ScopeId) {
    let mut tx = pool.begin().await.unwrap();
    let work_plan = open(&mut tx, execution_id, ScopeKind::WorkPlan, "/", None)
        .await
        .unwrap();
    let task_plan = open(
        &mut tx,
        execution_id,
        ScopeKind::TaskPlan,
        "/plan",
        Some(work_plan),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (work_plan, task_plan)
}

async fn arm(
    tx: &mut PgConnection,
    execution_id: Uuid,
    scope: ScopeId,
    due_at: Timestamp,
    key: &str,
) -> Result<scope::TimerId, TimerError> {
    timer::arm(
        tx,
        &NewTimer {
            execution_id,
            scope,
            kind: "task_wait_timeout",
            due_at,
            rule: None,
            idempotency_key: key,
        },
    )
    .await
}

async fn arm_committed(
    pool: &PgPool,
    execution_id: Uuid,
    scope: ScopeId,
    due_at: Timestamp,
    key: &str,
) -> scope::TimerId {
    let mut tx = pool.begin().await.unwrap();
    let id = arm(&mut tx, execution_id, scope, due_at, key)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    id
}

fn firing(due: &DueTimer) -> Box<RawValue> {
    RawValue::from_string(format!(
        "{{\"due_at\": \"{}\", \"key\": \"{}\"}}",
        due.due_at, due.idempotency_key
    ))
    .unwrap()
}

async fn row_version(pool: &PgPool, scope: ScopeId) -> i64 {
    sqlx::query_scalar("SELECT row_version FROM scope WHERE scope_id = $1")
        .bind(scope.0)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn leave_committed(pool: &PgPool, scope: ScopeId, seq: i64) -> Left {
    let version = row_version(pool, scope).await;
    let mut tx = pool.begin().await.unwrap();
    let left = scope::leave(&mut tx, scope, version, seq).await.unwrap();
    tx.commit().await.unwrap();
    left
}

/// A refusal no effect returns in these cases.
#[derive(Debug, thiserror::Error)]
#[error("the effect failed")]
struct EffectFailed;

/// Fires the earliest due timer through the scheduler's own path,
/// [`timer::fire_batch`] with a limit of one: the timer it fired, `None`
/// when none is due, or the failure that stopped it.
async fn fire_one<E, F>(
    pool: &PgPool,
    claimant: &str,
    at: ClaimInstant,
    effect: F,
) -> Result<Option<DueTimer>, FireError<E>>
where
    E: std::error::Error + 'static,
    F: timer::BatchFn<E>,
{
    let batch = timer::fire_batch(pool, claimant, at, 1, effect).await?;
    match batch.stopped {
        Some(error) => Err(error),
        None => Ok(batch.fired.into_iter().next()),
    }
}

/// The effect that records the timer's firing and writes nothing else.
fn recorded<'a>(
    _: &'a mut PgConnection,
    due: &'a DueTimer,
    _batch: &'a [DueTimer],
) -> BatchEffect<'a, EffectFailed> {
    Box::pin(async move { Ok(Some(firing(due))) })
}

#[tokio::test]
async fn two_schedulers_on_one_store_fire_each_timer_exactly_once() {
    if !admitted("two_schedulers_on_one_store_fire_each_timer_exactly_once") {
        return;
    }
    let (postgres, owner) = migrated().await;
    run(
        &owner,
        "CREATE TABLE fired_effect (timer_id uuid PRIMARY KEY, claimant text NOT NULL); \
         GRANT INSERT, SELECT ON fired_effect TO ferrotask_application",
    )
    .await
    .unwrap();
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let pool = application.pool().clone();
    let id = instance(&application).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    for n in 0..40 {
        arm_committed(&pool, id, task_plan, noon() - minutes(n), &format!("t{n}")).await;
    }
    let scheduler = |claimant: &'static str, pool: PgPool| async move {
        let mut fired = 0_u32;
        while fire_one(
            &pool,
            claimant,
            ClaimInstant::At(noon()),
            |tx, due, _batch| {
                Box::pin(async move {
                    sqlx::query("INSERT INTO fired_effect (timer_id, claimant) VALUES ($1, $2)")
                        .bind(due.id.0)
                        .bind(claimant)
                        .execute(&mut *tx)
                        .await
                        .map_err(|_effect| EffectFailed)?;
                    Ok::<_, EffectFailed>(Some(firing(due)))
                })
            },
        )
        .await
        .unwrap()
        .is_some()
        {
            fired += 1;
        }
        fired
    };
    let (one, other) = tokio::join!(
        scheduler("replica-1", pool.clone()),
        scheduler("replica-2", pool.clone())
    );
    assert_eq!(40, one + other, "every timer fired, none twice");
    let effects: i64 = sqlx::query_scalar("SELECT count(*) FROM fired_effect")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(40, effects, "one effect per timer");
    let unfired: i64 = sqlx::query_scalar("SELECT count(*) FROM timer WHERE fired_at IS NULL")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(0, unfired);
}

#[tokio::test]
async fn a_kill_mid_transaction_leaves_the_timer_for_the_next_loop() {
    if !admitted("a_kill_mid_transaction_leaves_the_timer_for_the_next_loop") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let other_replica = login_as(&postgres, &owner, "ferrotask_application").await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    let armed = arm_committed(&pool, id, task_plan, noon() - minutes(1), "wait").await;

    // A replica's session dies holding the claim: the server rolls it back.
    let mut dying = pool.acquire().await.unwrap().detach();
    sqlx::raw_sql("BEGIN").execute(&mut dying).await.unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut dying)
        .await
        .unwrap();
    let claimed = timer::claim_due(&mut dying, "replica-1", ClaimInstant::At(noon()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(armed, claimed.id);
    let killed: bool = sqlx::query_scalar("SELECT pg_terminate_backend($1)")
        .bind(pid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(killed, "the dying session is terminated");
    drop(dying);
    // Waits on the condition itself: the row lock is free once the dead session is rolled back.
    let mut probe = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM timer WHERE timer_id = $1 FOR UPDATE")
        .bind(armed.0)
        .execute(&mut *probe)
        .await
        .unwrap();
    probe.rollback().await.unwrap();

    let failed = fire_one(&pool, "replica-2", ClaimInstant::At(noon()), |_, _, _| {
        Box::pin(async { Err::<Option<Box<RawValue>>, _>(EffectFailed) })
    })
    .await;
    assert!(
        matches!(failed, Err(FireError::Effect(EffectFailed))),
        "{failed:?}"
    );
    // The failed firing has released the timer by the time it returns, so
    // another replica's session can lock it at once.
    let mut probe = other_replica.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM timer WHERE timer_id = $1 FOR UPDATE NOWAIT")
        .bind(armed.0)
        .execute(&mut *probe)
        .await
        .expect("the timer is free for the next loop");
    probe.rollback().await.unwrap();

    let fired = fire_one(&pool, "replica-2", ClaimInstant::At(noon()), recorded)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(armed, fired.id, "the next loop fires it");
    let claimant: String = sqlx::query_scalar("SELECT claimed_by FROM timer WHERE timer_id = $1")
        .bind(armed.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!("replica-2", claimant);
}

#[tokio::test]
async fn overdue_timers_fire_in_due_order_with_their_original_due_instant() {
    if !admitted("overdue_timers_fire_in_due_order_with_their_original_due_instant") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    for (key, ago) in [("third", 5), ("first", 30), ("second", 10)] {
        arm_committed(&pool, id, task_plan, noon() - minutes(ago), key).await;
    }
    arm_committed(&pool, id, task_plan, noon() + minutes(1), "later").await;
    let mut order = Vec::new();
    while let Some(due) = fire_one(&pool, "restarted", ClaimInstant::At(noon()), recorded)
        .await
        .unwrap()
    {
        order.push((due.idempotency_key.clone(), due.due_at));
    }
    assert_eq!(
        vec![
            ("first".to_owned(), noon() - minutes(30)),
            ("second".to_owned(), noon() - minutes(10)),
            ("third".to_owned(), noon() - minutes(5)),
        ],
        order,
        "due order, the timer not yet due left armed"
    );
}

#[tokio::test]
async fn the_database_clock_decides_when_a_timer_is_due() {
    if !admitted("the_database_clock_decides_when_a_timer_is_due") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    let micros: i64 =
        sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
            .fetch_one(&pool)
            .await
            .unwrap();
    let now = Timestamp::from_microsecond(micros).unwrap();
    let past = arm_committed(&pool, id, task_plan, now - minutes(60), "past").await;
    arm_committed(&pool, id, task_plan, now + minutes(60), "future").await;
    let mut fired = Vec::new();
    while let Some(due) = fire_one(&pool, "replica", ClaimInstant::Database, recorded)
        .await
        .unwrap()
    {
        fired.push(due.id);
    }
    assert_eq!(vec![past], fired, "only the timer due by clock_timestamp()");
}

#[tokio::test]
async fn arming_the_same_timer_twice_arms_it_once() {
    if !admitted("arming_the_same_timer_twice_arms_it_once") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    let first = arm_committed(&pool, id, task_plan, noon(), "wait").await;
    let again = arm_committed(&pool, id, task_plan, noon(), "wait").await;
    assert_eq!(first, again);
    let mut tx = pool.begin().await.unwrap();
    let taken = arm(&mut tx, id, task_plan, noon() + minutes(1), "wait").await;
    assert!(matches!(taken, Err(TimerError::KeyTaken)), "{taken:?}");
}

#[tokio::test]
async fn a_timer_keeps_its_local_rule() {
    if !admitted("a_timer_keeps_its_local_rule") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    let rule = LocalRule {
        zone: "Europe/Amsterdam".to_owned(),
        local_time: "2027-03-28T02:30:00".parse().unwrap(),
        recurrence: Some("P1D".to_owned()),
    };
    let due: Timestamp = "2027-03-28T01:30:00Z".parse().unwrap();
    let mut tx = pool.begin().await.unwrap();
    timer::arm(
        &mut tx,
        &NewTimer {
            execution_id: id,
            scope: task_plan,
            kind: "timer_wait",
            due_at: due,
            rule: Some(rule.clone()),
            idempotency_key: "daily",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let fired = fire_one(&pool, "replica", ClaimInstant::At(due), recorded)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        Some(rule),
        fired.rule,
        "the zone and rule it was armed with"
    );
    assert_eq!(due, fired.due_at);
}

#[tokio::test]
async fn leaving_a_scope_leaves_every_scope_inside_and_disarms_their_arms() {
    if !admitted("leaving_a_scope_leaves_every_scope_inside_and_disarms_their_arms") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (work_plan, task_plan) = plan_scopes(&pool, id).await;
    let mut tx = pool.begin().await.unwrap();
    let group = open(&mut tx, id, ScopeKind::Group, "/plan/g", Some(task_plan))
        .await
        .unwrap();
    let execution = open(
        &mut tx,
        id,
        ScopeKind::TaskExecution,
        "/plan/g/t",
        Some(group),
    )
    .await
    .unwrap();
    let inner = arm(&mut tx, id, execution, noon(), "inner").await.unwrap();
    let outer = arm(&mut tx, id, work_plan, noon(), "global").await.unwrap();
    let expressions = RawValue::from_string("[\"$x > 1\"]".to_owned()).unwrap();
    let subscription = timer::arm_subscription(
        &mut tx,
        &NewSubscription {
            execution_id: id,
            scope: group,
            expressions: &expressions,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let left = leave_committed(&pool, task_plan, 7).await;
    let scopes: Vec<_> = left.scopes.iter().map(|scope| scope.id).collect();
    assert_eq!(vec![task_plan, group, execution], scopes, "outermost first");
    assert_eq!(vec![inner], left.disarmed_timers);
    assert_eq!(vec![subscription], left.disarmed_subscriptions);

    let fired = fire_one(&pool, "replica", ClaimInstant::At(noon()), recorded)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outer, fired.id, "the work plan's timer is still armed");
    let none = fire_one(&pool, "replica", ClaimInstant::At(noon()), recorded)
        .await
        .unwrap();
    assert_eq!(None, none, "a disarmed timer never fires");
    let seqs: Vec<Option<i64>> = sqlx::query_scalar(
        "SELECT left_at_seq FROM scope WHERE execution_id = $1 ORDER BY opened_at, scope_id",
    )
    .bind(id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(vec![None, Some(7), Some(7), Some(7)], seqs);
}

#[tokio::test]
async fn nothing_opens_or_arms_in_a_left_scope() {
    if !admitted("nothing_opens_or_arms_in_a_left_scope") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    leave_committed(&pool, task_plan, 1).await;
    let mut tx = pool.begin().await.unwrap();
    let opened = open(&mut tx, id, ScopeKind::Group, "/plan/g", Some(task_plan)).await;
    assert!(matches!(opened, Err(ScopeError::Left)), "{opened:?}");
    tx.rollback().await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let armed = arm(&mut tx, id, task_plan, noon(), "late").await;
    assert!(matches!(armed, Err(TimerError::ScopeLeft)), "{armed:?}");
    tx.rollback().await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let again = scope::leave(&mut tx, task_plan, row_version(&pool, task_plan).await, 2).await;
    assert!(
        matches!(again, Err(ScopeError::Left)),
        "a scope is left once: {again:?}"
    );
}

#[tokio::test]
async fn a_scope_left_by_hand_with_an_armed_timer_is_refused_at_commit() {
    if !admitted("a_scope_left_by_hand_with_an_armed_timer_is_refused_at_commit") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    arm_committed(&pool, id, task_plan, noon(), "armed").await;
    let refused = run(
        &owner,
        format!(
            "UPDATE scope SET left_at_seq = 1 WHERE scope_id = '{}'",
            task_plan.0
        ),
    )
    .await
    .unwrap_err();
    let constraint = refused
        .as_database_error()
        .and_then(|error| error.constraint());
    assert_eq!(Some("scope_outlived"), constraint, "{refused}");
}

#[tokio::test]
async fn a_claimed_timer_that_is_not_fired_is_refused_at_commit() {
    if !admitted("a_claimed_timer_that_is_not_fired_is_refused_at_commit") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    arm_committed(&pool, id, task_plan, noon(), "claimed").await;
    let mut tx = pool.begin().await.unwrap();
    timer::claim_due(&mut tx, "replica", ClaimInstant::At(noon()))
        .await
        .unwrap()
        .unwrap();
    let refused = tx.commit().await.unwrap_err();
    let constraint = refused
        .as_database_error()
        .and_then(|error| error.constraint());
    assert_eq!(Some("timer_claim_fires"), constraint, "{refused}");
}

/// Waits until the backend `pid` waits on a lock, by the server's own
/// account of it.
async fn blocked_on_a_lock(pool: &PgPool, pid: i32) {
    for _ in 0..100_000 {
        let waiting: bool = sqlx::query_scalar(
            "SELECT coalesce(wait_event_type = 'Lock', false) FROM pg_stat_activity WHERE pid = $1",
        )
        .bind(pid)
        .fetch_optional(pool)
        .await
        .unwrap()
        .unwrap_or(false);
        if waiting {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("backend {pid} never waited on a lock");
}

#[tokio::test]
async fn a_claim_and_a_leave_of_its_scope_serialise_on_the_timer() {
    if !admitted("a_claim_and_a_leave_of_its_scope_serialise_on_the_timer") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let observer = Store::connect(&support::owner(&postgres), 1).await.unwrap();
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    let armed = arm_committed(&pool, id, task_plan, noon(), "racing").await;

    // The claim first: the leave waits on the timer, then finds it fired.
    let mut claim = pool.begin().await.unwrap();
    let due = timer::claim_due(&mut claim, "replica", ClaimInstant::At(noon()))
        .await
        .unwrap()
        .unwrap();
    let version = row_version(&pool, task_plan).await;
    let (pid_sender, pid) = tokio::sync::oneshot::channel();
    let leaving = {
        let pool = pool.clone();
        tokio::spawn(async move {
            let mut tx = pool.begin().await.unwrap();
            let backend: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            pid_sender.send(backend).unwrap();
            let left = scope::leave(&mut tx, task_plan, version, 3).await.unwrap();
            tx.commit().await.unwrap();
            left
        })
    };
    blocked_on_a_lock(observer.pool(), pid.await.unwrap()).await;
    timer::mark_fired(&mut claim, &due, &firing(&due))
        .await
        .unwrap();
    claim.commit().await.unwrap();
    let left = leaving.await.unwrap();
    assert!(
        left.disarmed_timers.is_empty(),
        "the fired timer is not disarmed"
    );
    let fired: bool = sqlx::query_scalar(
        "SELECT fired_at IS NOT NULL AND disarmed_at IS NULL FROM timer WHERE timer_id = $1",
    )
    .bind(armed.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(fired);

    // The leave first: the timer is never claimed.
    let other = instance(&owner).await;
    let (_, plan) = plan_scopes(&pool, other).await;
    let second = arm_committed(&pool, other, plan, noon(), "second").await;
    let left = leave_committed(&pool, plan, 4).await;
    assert_eq!(vec![second], left.disarmed_timers);
    let mut tx = pool.begin().await.unwrap();
    let none = timer::claim_due(&mut tx, "replica", ClaimInstant::At(noon()))
        .await
        .unwrap();
    assert_eq!(None, none);
}

async fn fire_all(pool: &PgPool) -> Vec<String> {
    let mut fired = Vec::new();
    while let Some(due) = fire_one(&pool.clone(), "replica", ClaimInstant::At(noon()), recorded)
        .await
        .unwrap()
    {
        fired.push(due.idempotency_key);
    }
    fired
}

// NOTE: docs/architecture.md section 25.1: "In safe mode ... no timer fires".
#[tokio::test]
async fn no_timer_fires_in_safe_mode() {
    if !admitted("no_timer_fires_in_safe_mode") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    arm_committed(&pool, id, task_plan, noon(), "held").await;
    run(
        &owner,
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq, \
         entered_by) VALUES ('entered', 1, decode(repeat('a1', 32), 'hex'), 0, 0, 'replica')",
    )
    .await
    .unwrap();
    assert!(fire_all(&pool).await.is_empty(), "held in safe mode");
    run(
        &owner,
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, lifted_by, lifted_at) \
         VALUES ('lifted', 2, decode(repeat('a2', 32), 'hex'), 'approver', clock_timestamp())",
    )
    .await
    .unwrap();
    assert_eq!(
        vec!["held".to_owned()],
        fire_all(&pool).await,
        "fires once lifted"
    );
}

// NOTE: docs/architecture.md section 25.10: "the timers of its running instances are held".
#[tokio::test]
async fn no_timer_fires_under_a_halt() {
    if !admitted("no_timer_fires_under_a_halt") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let halted = instance(&owner).await;
    let other = instance(&owner).await;
    let (_, halted_plan) = plan_scopes(&pool, halted).await;
    let (_, other_plan) = plan_scopes(&pool, other).await;
    arm_committed(&pool, halted, halted_plan, noon(), "halted").await;
    arm_committed(&pool, other, other_plan, noon() - minutes(1), "other").await;
    let halt = |scope: &str, hash: &str, halted: bool, entry: &str| {
        format!(
            "INSERT INTO halt (scope, artefact_hash, halted, set_by, reason, journal_entry) \
             VALUES ('{scope}', {hash}, {halted}, 'approver', 'recall', decode(repeat('{entry}', 32), 'hex'))"
        )
    };
    run(&owner, halt("global", "NULL", true, "b1"))
        .await
        .unwrap();
    assert!(
        fire_all(&pool).await.is_empty(),
        "the global halt holds every timer"
    );
    run(&owner, halt("global", "NULL", false, "b2"))
        .await
        .unwrap();
    run(
        &owner,
        halt(
            "artefact",
            &format!("sha256('{halted}'::bytea)"),
            true,
            "b3",
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        vec!["other".to_owned()],
        fire_all(&pool).await,
        "a halt holds only its artefact's timers"
    );
    run(
        &owner,
        halt(
            "artefact",
            &format!("sha256('{halted}'::bytea)"),
            false,
            "b4",
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        vec!["halted".to_owned()],
        fire_all(&pool).await,
        "fires once released"
    );
}

/// A deterministic sequence of pseudo-random choices (a 64-bit LCG), so a
/// failing sequence replays from its seed.
struct Choices(u64);

impl Choices {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % bound
    }
}

/// The violations of section 7.5's invariant in `execution_id`: a live scope
/// inside a left one, and an armed timer or subscription in a left scope.
async fn violations(pool: &PgPool, execution_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT \
           (SELECT count(*) FROM scope c JOIN scope p ON p.scope_id = c.enclosing_scope \
            WHERE c.execution_id = $1 AND c.left_at_seq IS NULL AND p.left_at_seq IS NOT NULL) \
         + (SELECT count(*) FROM timer t JOIN scope s ON s.scope_id = t.scope_id \
            WHERE t.execution_id = $1 AND s.left_at_seq IS NOT NULL \
              AND t.fired_at IS NULL AND t.claimed_at IS NULL AND t.disarmed_at IS NULL) \
         + (SELECT count(*) FROM subscription b JOIN scope s ON s.scope_id = b.scope_id \
            WHERE b.execution_id = $1 AND s.left_at_seq IS NOT NULL AND b.disarmed_at IS NULL)",
    )
    .bind(execution_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

// NOTE: docs/architecture.md section 7.5: "No arm outlives its scope and no scope outlives the
// scope that encloses it", held over random sequences of opens, arms, firings and leaves.
#[tokio::test]
async fn no_arm_outlives_its_scope() {
    if !admitted("no_arm_outlives_its_scope") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let expressions = RawValue::from_string("[\"$x\"]".to_owned()).unwrap();
    for seed in 1..=12_u64 {
        let id = instance(&owner).await;
        let (work_plan, _) = plan_scopes(&pool, id).await;
        let mut choices = Choices(seed);
        let mut live: Vec<ScopeId> = vec![work_plan];
        let mut seq = 0_i64;
        for step in 0..60_usize {
            let mut tx = pool.begin().await.unwrap();
            let target = live[choices.below(live.len())];
            match choices.below(5) {
                0 | 1 => {
                    let kind = [
                        ScopeKind::Group,
                        ScopeKind::Branch,
                        ScopeKind::TaskExecution,
                    ][choices.below(3)];
                    let path = format!("/s{seed}/{step}");
                    let opened = open(&mut tx, id, kind, &path, Some(target)).await.unwrap();
                    live.push(opened);
                }
                2 => {
                    let due = noon() - minutes(i64::try_from(choices.below(30)).unwrap());
                    arm(&mut tx, id, target, due, &format!("{seed}-{step}"))
                        .await
                        .unwrap();
                }
                3 => {
                    timer::arm_subscription(
                        &mut tx,
                        &NewSubscription {
                            execution_id: id,
                            scope: target,
                            expressions: &expressions,
                        },
                    )
                    .await
                    .unwrap();
                }
                _ if target != work_plan => {
                    seq += 1;
                    let version: i64 =
                        sqlx::query_scalar("SELECT row_version FROM scope WHERE scope_id = $1")
                            .bind(target.0)
                            .fetch_one(&mut *tx)
                            .await
                            .unwrap();
                    let left = scope::leave(&mut tx, target, version, seq).await.unwrap();
                    let gone: BTreeSet<ScopeId> =
                        left.scopes.iter().map(|scope| scope.id).collect();
                    live.retain(|scope| !gone.contains(scope));
                }
                _ => {
                    if let Some(due) =
                        timer::claim_due(&mut tx, "replica", ClaimInstant::At(noon()))
                            .await
                            .unwrap()
                    {
                        timer::mark_fired(&mut tx, &due, &firing(&due))
                            .await
                            .unwrap();
                    }
                }
            }
            tx.commit()
                .await
                .unwrap_or_else(|error| panic!("seed {seed} step {step} did not commit: {error}"));
            assert_eq!(0, violations(&pool, id).await, "seed {seed} step {step}");
        }
        while fire_one(&pool, "replica", ClaimInstant::At(noon()), recorded)
            .await
            .unwrap()
            .is_some()
        {}
        assert_eq!(0, violations(&pool, id).await, "seed {seed} after firing");
    }
}

/// A choice group with two branch scopes, each with an armed event timer,
/// committed.
async fn choice_scopes(pool: &PgPool, execution_id: Uuid) -> (ScopeId, ScopeId, ScopeId) {
    let (_, task_plan) = plan_scopes(pool, execution_id).await;
    let mut tx = pool.begin().await.unwrap();
    let group = open(
        &mut tx,
        execution_id,
        ScopeKind::Group,
        "/plan/c",
        Some(task_plan),
    )
    .await
    .unwrap();
    let left = open(
        &mut tx,
        execution_id,
        ScopeKind::Branch,
        "/plan/c/a",
        Some(group),
    )
    .await
    .unwrap();
    let right = open(
        &mut tx,
        execution_id,
        ScopeKind::Branch,
        "/plan/c/b",
        Some(group),
    )
    .await
    .unwrap();
    arm(&mut tx, execution_id, left, noon(), "event-a")
        .await
        .unwrap();
    arm(&mut tx, execution_id, right, noon(), "event-b")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (group, left, right)
}

fn read(scope: ScopeId, expected: i64) -> scope::Read {
    scope::Read { scope, expected }
}

#[tokio::test]
async fn a_choice_records_its_branch_and_disarms_the_unchosen_branches() {
    if !admitted("a_choice_records_its_branch_and_disarms_the_unchosen_branches") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (group, chosen, unchosen) = choice_scopes(&pool, id).await;
    let mut tx = pool.begin().await.unwrap();
    let done = scope::choose(
        &mut tx,
        read(group, row_version(&pool, group).await),
        "a",
        &[read(unchosen, row_version(&pool, unchosen).await)],
        11,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(1, done.left.len());
    assert_eq!(
        1,
        done.left[0].disarmed_timers.len(),
        "the unchosen event is disarmed"
    );
    let rows = scope::scopes(&mut pool.acquire().await.unwrap(), id)
        .await
        .unwrap();
    let row = |scope: ScopeId| rows.iter().find(|row| row.id == scope).unwrap().clone();
    assert_eq!(Some("a".to_owned()), row(group).decided_branch);
    assert_eq!(done.row_version, row(group).row_version);
    assert_eq!(
        None,
        row(chosen).left_at_seq,
        "the chosen branch stays live"
    );
    assert_eq!(Some(11), row(unchosen).left_at_seq);
}

#[tokio::test]
async fn a_choice_decides_once() {
    if !admitted("a_choice_decides_once") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (group, left, right) = choice_scopes(&pool, id).await;
    let version = row_version(&pool, group).await;
    let (left_version, right_version) = (
        row_version(&pool, left).await,
        row_version(&pool, right).await,
    );

    let mut first = pool.begin().await.unwrap();
    scope::choose(
        &mut first,
        read(group, version),
        "a",
        &[read(right, right_version)],
        3,
    )
    .await
    .unwrap();
    let second_pool = pool.clone();
    let second = tokio::spawn(async move {
        let mut tx = second_pool.begin().await.unwrap();
        scope::choose(
            &mut tx,
            read(group, version),
            "b",
            &[read(left, left_version)],
            4,
        )
        .await
    });
    first.commit().await.unwrap();
    assert!(
        matches!(second.await.unwrap(), Err(ScopeError::Decided)),
        "the concurrent choice waits on the group's row and is refused"
    );

    let mut tx = pool.begin().await.unwrap();
    let stale = scope::choose(&mut tx, read(group, version), "b", &[], 5).await;
    assert!(matches!(stale, Err(ScopeError::Decided)), "{stale:?}");
}

#[tokio::test]
async fn a_choice_read_at_a_stale_row_version_is_refused() {
    if !admitted("a_choice_read_at_a_stale_row_version_is_refused") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (group, _, right) = choice_scopes(&pool, id).await;
    let version = row_version(&pool, group).await;
    let mut tx = pool.begin().await.unwrap();
    let stale = scope::choose(
        &mut tx,
        read(group, version + 1),
        "a",
        &[read(right, row_version(&pool, right).await)],
        3,
    )
    .await;
    assert!(
        matches!(stale, Err(ScopeError::Conflict { expected }) if expected == version + 1),
        "{stale:?}"
    );
}

/// Logs each firing of `due` by `claimant` in `fired_effect`.
fn logged(claimant: &'static str) -> impl timer::BatchFn<EffectFailed> {
    move |tx, due, _batch| {
        Box::pin(async move {
            sqlx::query("INSERT INTO fired_effect (timer_id, claimant) VALUES ($1, $2)")
                .bind(due.id.0)
                .bind(claimant)
                .execute(&mut *tx)
                .await
                .map_err(|_effect| EffectFailed)?;
            Ok(Some(firing(due)))
        })
    }
}

#[tokio::test]
async fn two_schedulers_firing_batches_fire_each_timer_exactly_once() {
    if !admitted("two_schedulers_firing_batches_fire_each_timer_exactly_once") {
        return;
    }
    let (postgres, owner) = migrated().await;
    run(
        &owner,
        "CREATE TABLE fired_effect (timer_id uuid PRIMARY KEY, claimant text NOT NULL); \
         GRANT INSERT, SELECT ON fired_effect TO ferrotask_application",
    )
    .await
    .unwrap();
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let pool = application.pool().clone();
    let id = instance(&application).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    for n in 0..100 {
        arm_committed(&pool, id, task_plan, noon() - minutes(n), &format!("t{n}")).await;
    }
    let scheduler = |claimant: &'static str, pool: PgPool| async move {
        let mut fired = 0_usize;
        loop {
            let batch = timer::fire_batch(
                &pool,
                claimant,
                ClaimInstant::At(noon()),
                7,
                logged(claimant),
            )
            .await
            .unwrap();
            assert!(batch.stopped.is_none());
            assert!(batch.fired.len() <= 7, "a batch keeps to its limit");
            if batch.fired.is_empty() {
                return fired;
            }
            fired += batch.fired.len();
        }
    };
    let (one, other) = tokio::join!(
        scheduler("replica-1", pool.clone()),
        scheduler("replica-2", pool.clone())
    );
    assert_eq!(100, one + other, "every timer fired, none twice");
    let effects: i64 = sqlx::query_scalar("SELECT count(*) FROM fired_effect")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(100, effects, "each effect is written once");
}

#[tokio::test]
async fn a_failing_effect_ends_its_batch_and_frees_only_its_timer() {
    if !admitted("a_failing_effect_ends_its_batch_and_frees_only_its_timer") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    for (key, ago) in [("first", 30), ("second", 20), ("third", 10), ("fourth", 5)] {
        arm_committed(&pool, id, task_plan, noon() - minutes(ago), key).await;
    }
    let batch = timer::fire_batch(
        &pool,
        "replica-1",
        ClaimInstant::At(noon()),
        10,
        |_tx, due: &DueTimer, _batch: &[DueTimer]| -> BatchEffect<'_, EffectFailed> {
            let fails = due.idempotency_key == "third";
            let record = firing(due);
            Box::pin(async move { (!fails).then_some(Some(record)).ok_or(EffectFailed) })
        },
    )
    .await
    .unwrap();
    let keys: Vec<&str> = batch
        .fired
        .iter()
        .map(|due| due.idempotency_key.as_str())
        .collect();
    assert_eq!(vec!["first", "second"], keys, "the timers before it commit");
    assert!(matches!(
        batch.stopped,
        Some(FireError::Effect(EffectFailed))
    ));
    let states: Vec<(String, bool, bool)> = sqlx::query_as(
        "SELECT idempotency_key, claimed_at IS NOT NULL, fired_at IS NOT NULL FROM timer \
         ORDER BY due_at",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        vec![
            ("first".to_owned(), true, true),
            ("second".to_owned(), true, true),
            ("third".to_owned(), false, false),
            ("fourth".to_owned(), false, false),
        ],
        states,
        "the failed timer's claim is rolled back and the batch ends before the next"
    );
}

#[tokio::test]
async fn a_batch_in_safe_mode_fires_nothing() {
    if !admitted("a_batch_in_safe_mode_fires_nothing") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let pool = owner.pool().clone();
    let id = instance(&owner).await;
    let (_, task_plan) = plan_scopes(&pool, id).await;
    arm_committed(&pool, id, task_plan, noon() - minutes(1), "due").await;
    ferrotask_store::journal::enter_safe_mode(&pool, support::signer().as_ref(), None)
        .await
        .unwrap()
        .expect("the store was not in safe mode");
    let batch = timer::fire_batch(
        &pool,
        "replica-1",
        ClaimInstant::At(noon()),
        10,
        |_tx, due: &DueTimer, _batch: &[DueTimer]| -> BatchEffect<'_, EffectFailed> {
            let record = firing(due);
            Box::pin(async move { Ok(Some(record)) })
        },
    )
    .await
    .unwrap();
    assert!(batch.fired.is_empty(), "safe mode holds every timer");
}
