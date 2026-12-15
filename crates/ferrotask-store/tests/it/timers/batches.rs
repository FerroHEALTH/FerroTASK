// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Timers fired in batches (section 7.5): each fires exactly once across
//! schedulers, a failing effect frees only its own timer, and safe mode
//! fires nothing.

use super::*;

use ferrotask_store::timer::{self, BatchEffect, ClaimInstant, DueTimer, FireError};
use sqlx::PgPool;

use crate::support::{self, admitted, login_as, migrated, run};

/// Logs each firing of `due` by `claimant` in `fired_effect`.
fn logged(claimant: &'static str) -> impl timer::BatchFn<EffectFailed> {
    move |tx, _kept, due, _batch| {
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
        |_tx, _kept, due: &DueTimer, _batch: &[DueTimer]| -> BatchEffect<'_, EffectFailed> {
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
    ferrotask_store::journal::safe_mode::enter_safe_mode(&pool, support::signer().as_ref(), None)
        .await
        .unwrap()
        .expect("the store was not in safe mode");
    let batch = timer::fire_batch(
        &pool,
        "replica-1",
        ClaimInstant::At(noon()),
        10,
        |_tx, _kept, due: &DueTimer, _batch: &[DueTimer]| -> BatchEffect<'_, EffectFailed> {
            let record = firing(due);
            Box::pin(async move { Ok(Some(record)) })
        },
    )
    .await
    .unwrap();
    assert!(batch.fired.is_empty(), "safe mode holds every timer");
}
