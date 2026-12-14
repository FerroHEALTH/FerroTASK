// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Scopes and their arms (section 8.3): leaving a scope leaves what it
//! holds and disarms its arms, nothing opens in a left scope, no arm
//! outlives its scope, and a choice disarms its unchosen branches once.

use super::*;
use std::collections::BTreeSet;

use ferrotask_store::scope::{self, ScopeError, ScopeId, ScopeKind};
use ferrotask_store::store::Store;
use ferrotask_store::timer::{self, ClaimInstant, NewSubscription, TimerError};
use serde_json::value::RawValue;
use sqlx::PgPool;
use uuid::Uuid;

use crate::support::{self, admitted, migrated, run};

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
