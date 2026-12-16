// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Scopes, durable timers and subscriptions (sections 7.5 and 8.3): each
//! timer takes effect exactly once across schedulers and restarts, a
//! disarmed timer never fires, and no arm outlives its scope.

mod batches;
mod scopes;

use std::sync::atomic::{AtomicU64, Ordering};

use ferrotask_store::scope::{self, Left, NewScope, ScopeError, ScopeId, ScopeKind};
use ferrotask_store::store::Store;
use ferrotask_store::timer::{
    self, BatchEffect, ClaimInstant, DueTimer, FireError, LocalRule, NewTimer, TimerError,
};
use ferrotask_store::unit::Kept;
use jiff::{SignedDuration, Timestamp};
use serde_json::value::RawValue;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::support::{admitted, login_as, migrated, run};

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
             {deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, {deployed_columns}) \
             VALUES ('{id}', sha256('{id}'::bytea), 'group', 'active', '{{}}', {deployed_values})",
            deploy = crate::records::DEPLOY,
            deployed_columns = crate::records::DEPLOYED_COLUMNS,
            deployed_values = crate::records::DEPLOYED_VALUES,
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
    _kept: &'a mut Kept,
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
            |tx, _kept, due, _batch| {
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

    let failed = fire_one(
        &pool,
        "replica-2",
        ClaimInstant::At(noon()),
        |_, _, _, _| Box::pin(async { Err::<Option<Box<RawValue>>, _>(EffectFailed) }),
    )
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
    let now = ferrotask_store::clock::now(&pool).await.unwrap();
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
