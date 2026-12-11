// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Scopes follow the execution records (`docs/architecture.md` section 7.5;
//! PROC 2.0.0 draft, "Timing and events", Arming): a write that creates a
//! record opens its scope inside its enclosing record's, a write that ends
//! a record leaves its scope and disarms what is armed in it, and no arm
//! outlives its scope, over many executions.

use ferrotask_store::execution::{self, Change, Write};
use ferrotask_store::scope::{self, ScopeId, ScopeKind};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::timer::{self, NewTimer};
use uuid::Uuid;

use crate::events;
use crate::records::{self, plan_of, recording, task_of};
use crate::support::{admitted, login_as, migrated};

/// The live scopes of `execution`, as (kind, record) in opening order.
async fn live(store: &Store, execution: Uuid) -> Vec<(ScopeKind, Uuid)> {
    let mut conn = store.pool().acquire().await.unwrap();
    scope::scopes(&mut conn, execution)
        .await
        .unwrap()
        .into_iter()
        .filter(|row| row.left_at_seq.is_none())
        .map(|row| (row.kind, row.record))
        .collect()
}

/// Arms a timer keyed `key` in `scope`, committed.
async fn arm(store: &Store, execution: Uuid, scope: ScopeId, key: &str) {
    let mut tx = store.pool().begin().await.unwrap();
    timer::arm(
        &mut tx,
        &NewTimer {
            execution_id: execution,
            scope,
            kind: "event",
            due_at: "2031-01-06T08:00:00Z".parse().unwrap(),
            rule: None,
            idempotency_key: key,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// The live scope of `record`.
async fn scope_of(store: &Store, execution: Uuid, record: Uuid) -> Option<ScopeId> {
    let mut conn = store.pool().acquire().await.unwrap();
    scope::live_of(&mut conn, execution, record)
        .await
        .unwrap()
        .map(|row| row.id)
}

/// The armed timers of `execution` by idempotency key, in key order.
async fn armed(store: &Store, execution: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT idempotency_key FROM timer WHERE execution_id = $1 \
         AND disarmed_at IS NULL AND fired_at IS NULL ORDER BY idempotency_key",
    )
    .bind(execution)
    .fetch_all(store.pool())
    .await
    .unwrap()
}

/// Moves the task of `execution` from `from` to `to` by `verb`.
async fn move_task(
    store: &Store,
    execution: Uuid,
    key: Option<&SubjectKey>,
    (from, verb, to): (&str, &str, &str),
) {
    let mut tx = store.pool().begin().await.unwrap();
    let task = task_of(execution);
    let stored = execution::item(&mut tx, task, key).await.unwrap();
    let moved = records::task(task, plan_of(execution), to, false);
    execution::write(
        &mut tx,
        execution,
        &Change {
            items: vec![Write::Changed {
                record: &moved,
                row_version: stored.row_version,
            }],
            ..Change::default()
        },
        records::pending([events::moved(0, task, from, verb, to)]),
        recording(key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// Ends `execution`, active, as `cancelled`.
async fn cancel(store: &Store, execution: Uuid, key: Option<&SubjectKey>) {
    let mut tx = store.pool().begin().await.unwrap();
    let stored = execution::work_plan(&mut tx, execution, key).await.unwrap();
    let ended = records::work_plan(execution, "cancelled", key.is_some());
    execution::write(
        &mut tx,
        execution,
        &Change {
            work_plan: Some((&ended, stored.row_version)),
            ..Change::default()
        },
        records::pending([events::status(0, execution, "active", "cancelled", None)]),
        recording(key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn each_record_opens_its_scope_inside_its_enclosing_record_s() {
    if !admitted("each_record_opens_its_scope_inside_its_enclosing_record_s") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let execution = Uuid::from_u128(0x5c0e_0001);
    records::seed(&store, execution, None, "available").await;
    assert_eq!(
        vec![
            (ScopeKind::WorkPlan, execution),
            (ScopeKind::TaskPlan, plan_of(execution)),
            (ScopeKind::TaskExecution, task_of(execution)),
        ],
        live(&store, execution).await
    );
    let mut conn = store.pool().acquire().await.unwrap();
    let rows = scope::scopes(&mut conn, execution).await.unwrap();
    assert_eq!(
        None, rows[0].enclosing,
        "the work plan's scope is outermost"
    );
    assert_eq!(
        Some(rows[0].id),
        rows[1].enclosing,
        "the plan's is inside it"
    );
    assert_eq!(
        Some(rows[1].id),
        rows[2].enclosing,
        "the task's is inside the plan's"
    );
}

#[tokio::test]
async fn a_record_created_ended_opens_and_leaves_its_scope_in_one_write() {
    if !admitted("a_record_created_ended_opens_and_leaves_its_scope_in_one_write") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let execution = Uuid::from_u128(0x5c0e_0002);
    records::seed(&store, execution, None, "completed").await;
    assert_eq!(
        vec![
            (ScopeKind::WorkPlan, execution),
            (ScopeKind::TaskPlan, plan_of(execution)),
        ],
        live(&store, execution).await,
        "the completed task's scope is left"
    );
}

#[tokio::test]
async fn ending_a_task_leaves_its_scope_and_disarms_its_timers_only() {
    if !admitted("ending_a_task_leaves_its_scope_and_disarms_its_timers_only") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let execution = Uuid::from_u128(0x5c0e_0003);
    records::seed(&store, execution, None, "available").await;
    let task_scope = scope_of(&store, execution, task_of(execution))
        .await
        .unwrap();
    let plan_scope = scope_of(&store, execution, plan_of(execution))
        .await
        .unwrap();
    arm(&store, execution, task_scope, "task-timeout").await;
    arm(&store, execution, plan_scope, "plan-timeout").await;
    move_task(&store, execution, None, ("available", "start", "underway")).await;
    assert_eq!(
        vec!["plan-timeout", "task-timeout"],
        armed(&store, execution).await,
        "a task that moves on without ending keeps its arms"
    );
    move_task(&store, execution, None, ("underway", "finish", "completed")).await;
    assert_eq!(None, scope_of(&store, execution, task_of(execution)).await);
    assert_eq!(
        vec!["plan-timeout"],
        armed(&store, execution).await,
        "the task's end disarms its timer and leaves the plan's"
    );
    cancel(&store, execution, None).await;
    assert_eq!(
        Vec::<(ScopeKind, Uuid)>::new(),
        live(&store, execution).await,
        "the end leaves every scope"
    );
    assert_eq!(Vec::<String>::new(), armed(&store, execution).await);
}

#[tokio::test]
async fn rearm_disarms_the_open_timers_and_arms_the_recomputed_set() {
    if !admitted("rearm_disarms_the_open_timers_and_arms_the_recomputed_set") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let execution = Uuid::from_u128(0x5c0e_0004);
    records::seed(&store, execution, None, "available").await;
    let task_scope = scope_of(&store, execution, task_of(execution))
        .await
        .unwrap();
    arm(&store, execution, task_scope, "kept-key").await;
    arm(&store, execution, task_scope, "dropped-key").await;
    let due = "2031-02-01T08:00:00Z".parse().unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    let ids = timer::rearm(
        &mut tx,
        execution,
        &[
            NewTimer {
                execution_id: execution,
                scope: task_scope,
                kind: "event",
                due_at: due,
                rule: None,
                idempotency_key: "kept-key",
            },
            NewTimer {
                execution_id: execution,
                scope: task_scope,
                kind: "event",
                due_at: due,
                rule: None,
                idempotency_key: "new-key",
            },
        ],
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(2, ids.len());
    assert_eq!(vec!["kept-key", "new-key"], armed(&store, execution).await);
    let (rows, disarmed): (i64, i64) =
        sqlx::query_as("SELECT count(*), count(disarmed_at) FROM timer WHERE execution_id = $1")
            .bind(execution)
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!((4, 2), (rows, disarmed), "the old timers stay, disarmed");
    let recomputed: String = sqlx::query_scalar(
        "SELECT due_at::text FROM timer WHERE idempotency_key = 'kept-key' AND disarmed_at IS NULL",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert!(recomputed.starts_with("2031-02-01"), "{recomputed}");
}

/// A deterministic generator, so a failing case names its seed.
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }
}

#[tokio::test]
async fn no_arm_outlives_its_record_s_scope_over_executions() {
    if !admitted("no_arm_outlives_its_record_s_scope_over_executions") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut rng = Lcg(0x5c0e_5eed);
    for case in 0..40_u8 {
        let execution = Uuid::from_u128(0x5c0e_1000 + u128::from(case));
        records::seed(&store, execution, None, "available").await;
        let records = [execution, plan_of(execution), task_of(execution)];
        for n in 0..rng.below(6) {
            let record = records[usize::try_from(rng.below(3)).unwrap()];
            let scope = scope_of(&store, execution, record).await.unwrap();
            arm(&store, execution, scope, &format!("{execution}-{n}")).await;
        }
        let cancelled = match rng.below(3) {
            0 => {
                move_task(
                    &store,
                    execution,
                    None,
                    ("available", "cancel", "cancelled"),
                )
                .await;
                false
            }
            1 => {
                cancel(&store, execution, None).await;
                true
            }
            _ => false,
        };
        // NOTE: docs/architecture.md section 7.5: every scope left holds no armed timer.
        let outliving: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM timer t JOIN scope s USING (scope_id) \
             WHERE t.execution_id = $1 AND s.left_at_seq IS NOT NULL \
               AND t.disarmed_at IS NULL AND t.fired_at IS NULL",
        )
        .bind(execution)
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(0, outliving, "case {case}: an arm outlives its scope");
        let live_scopes = live(&store, execution).await.len();
        let open_records: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM work_plan_execution WHERE execution_id = $1 \
                AND status NOT IN ('completed', 'cancelled', 'abandoned', 'failed', 'entered_in_error')) \
              + (SELECT count(*) FROM task_plan_execution WHERE execution_id = $1 \
                AND status NOT IN ('completed', 'cancelled', 'abandoned', 'failed', 'entered_in_error')) \
              + (SELECT count(*) FROM item_execution WHERE execution_id = $1 \
                AND state NOT IN ('completed', 'cancelled', 'abandoned', 'failed', 'entered_in_error'))",
        )
        .bind(execution)
        .fetch_one(store.pool())
        .await
        .unwrap();
        let want = if cancelled { 0 } else { open_records };
        assert_eq!(
            want,
            i64::try_from(live_scopes).unwrap(),
            "case {case}: the live scopes are the open records' (cancelled: {cancelled})"
        );
    }
}
