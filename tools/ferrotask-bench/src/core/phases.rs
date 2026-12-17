// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The measured phases of the core benchmark: a timer burst across two
//! replicas, a replica killed mid-burst, and the timers left armed.

use super::{
    BURST_BUDGET, Burst, CoreBenchError, FIRST_BURST, Kill, Leave, Options, Replica, SPREAD,
    WATCH_INTERVAL,
};
use crate::history::instances;
use ferrotask_store::clock;
use ferrotask_store::scope::{self, NewScope, ScopeKind};
use ferrotask_store::seal::random_id;
use ferrotask_store::store::Store;
use ferrotask_store::timer::{self, NewTimer};
use jiff::Timestamp;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use uuid::Uuid;

/// The fired count of burst `burst`'s timers.
async fn fired_of(owner: &Store, burst: i32) -> Result<i64, CoreBenchError> {
    Ok(sqlx::query_scalar(
        "SELECT count(t.fired_at) FROM timer t JOIN bench_burst b USING (execution_id) WHERE b.burst = $1",
    )
    .bind(burst)
    .fetch_one(owner.pool())
    .await?)
}

/// Waits until every timer of burst `burst`, `timers` of them, has fired,
/// at most [`BURST_BUDGET`].
async fn all_fired(owner: &Store, burst: i32, timers: i64) -> Result<(), CoreBenchError> {
    let deadline = Instant::now() + BURST_BUDGET;
    while fired_of(owner, burst).await? < timers {
        if Instant::now() >= deadline {
            return Err(CoreBenchError::Budget);
        }
        tokio::time::sleep(WATCH_INTERVAL).await;
    }
    Ok(())
}

/// The statements the bench application login ran since the last reset.
async fn statements(owner: &Store) -> Result<i64, CoreBenchError> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(sum(calls), 0)::bigint FROM pg_stat_statements \
         WHERE userid = (SELECT oid FROM pg_roles WHERE rolname = 'ferrotask_application_bench')",
    )
    .fetch_one(owner.pool())
    .await?)
}

/// Fires burst 1 through both replicas' `Scheduler::run` and measures it.
pub(super) async fn burst(owner: &Store, replicas: [Replica; 2]) -> Result<Burst, CoreBenchError> {
    let timers: i64 = sqlx::query_scalar("SELECT count(*) FROM bench_burst WHERE burst = 1")
        .fetch_one(owner.pool())
        .await?;
    sqlx::query("SELECT pg_stat_statements_reset()")
        .execute(owner.pool())
        .await?;
    let started = clock::now(owner.pool()).await?;
    let (stop, running) = watch::channel(false);
    let loops: Vec<_> = replicas
        .into_iter()
        .map(|replica| tokio::spawn(replica.scheduler.run(replica.settings, running.clone())))
        .collect();
    let waited = all_fired(owner, 1, timers).await;
    let _sent = stop.send(true);
    for running in loops {
        running.await?;
    }
    waited?;
    let counted = statements(owner).await?;
    let (fired, p50, p99, max, claims_per_second): (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT count(fired_at), \
           coalesce(round(percentile_cont(0.5) WITHIN GROUP (ORDER BY lag))::bigint, 0), \
           coalesce(round(percentile_cont(0.99) WITHIN GROUP (ORDER BY lag))::bigint, 0), \
           coalesce(round(max(lag))::bigint, 0), \
           coalesce(round(count(fired_at) * 1000 / nullif(max(lag), 0))::bigint, 0) \
         FROM (SELECT t.fired_at, (extract(epoch FROM t.fired_at - \
                 (timestamptz 'epoch' + $1 * interval '1 microsecond')) * 1000)::float8 AS lag \
               FROM timer t JOIN bench_burst b USING (execution_id) WHERE b.burst = 1) f",
    )
    .bind(started.as_microsecond())
    .fetch_one(owner.pool())
    .await?;
    let statements_per_firing = counted.checked_div(fired).unwrap_or(0);
    let burst = Burst {
        timers,
        fired,
        claims_per_second,
        lag_p50_millis: p50,
        lag_p99_millis: p99,
        lag_max_millis: max,
        statements_per_firing,
    };
    println!(
        "burst through Scheduler::run: {fired} of {timers} fired at {claims_per_second}/s, lag p50 {} ms, p99 {} ms, max {} ms, {statements_per_firing} statements per firing",
        burst.lag_p50_millis, burst.lag_p99_millis, burst.lag_max_millis
    );
    Ok(burst)
}

/// Fires burst 2 through both replicas' `Scheduler::run`, kills the first
/// once half of it has fired, and counts each timer's firings.
pub(super) async fn kill(owner: &Store, replicas: [Replica; 2]) -> Result<Kill, CoreBenchError> {
    let [one, other] = replicas;
    let timers: i64 = sqlx::query_scalar("SELECT count(*) FROM bench_burst WHERE burst = 2")
        .fetch_one(owner.pool())
        .await?;
    let (stop, running) = watch::channel(false);
    let killed_pool = one.store.clone();
    let first = tokio::spawn(one.scheduler.run(one.settings, running.clone()));
    let second = tokio::spawn(other.scheduler.run(other.settings, running));
    let count = "SELECT count(*) FROM bench_firing f JOIN timer t USING (timer_id) \
                 JOIN bench_burst b USING (execution_id) WHERE b.burst = 2";
    let killed_after = loop {
        let fired: i64 = sqlx::query_scalar(count).fetch_one(owner.pool()).await?;
        if fired * 2 >= timers || first.is_finished() {
            first.abort();
            killed_pool.pool().close().await;
            break fired;
        }
        tokio::time::sleep(WATCH_INTERVAL).await;
    };
    // NOTE: no specification governs this: our own design; an aborted loop
    // is the replica's process dying, its pool closed as the server ends it.
    let _aborted = first.await;
    let waited = all_fired(owner, 2, timers).await;
    let _sent = stop.send(true);
    second.await?;
    waited?;
    let (fired_once, fired_twice, never): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE n = 1), count(*) FILTER (WHERE n > 1), count(*) FILTER (WHERE n = 0) \
         FROM (SELECT t.timer_id, count(f.timer_id) AS n FROM timer t \
               JOIN bench_burst b USING (execution_id) \
               LEFT JOIN bench_firing f USING (timer_id) \
               WHERE b.burst = 2 GROUP BY t.timer_id) c",
    )
    .fetch_one(owner.pool())
    .await?;
    println!(
        "kill after {killed_after} of {timers}: {fired_once} fired once, {fired_twice} twice, {never} never"
    );
    Ok(Kill {
        timers,
        killed_after,
        fired_once,
        fired_twice,
        never,
    })
}

/// The 50,000 work plan executions with one work plan scope each, and
/// their timers spread over [`SPREAD`] from `first`, none due while the
/// run lasts: the store's size the bursts fire in. Written in bulk by the
/// owner, as setup; the measures run the store's own code.
pub(super) async fn arm_all(
    owner: &Store,
    options: &Options,
    first: Timestamp,
) -> Result<i64, CoreBenchError> {
    instances(owner, options.executions).await?;
    sqlx::query(
        "INSERT INTO scope (scope_id, execution_id, kind, record_uid) \
         SELECT gen_random_uuid(), execution_id, 'work_plan', execution_id FROM work_plan_execution",
    )
    .execute(owner.pool())
    .await?;
    let total = i64::try_from(
        options
            .executions
            .saturating_mul(options.timers_per_execution),
    )?;
    let spread_micros = i64::try_from(SPREAD.as_micros())?;
    sqlx::query(
        "INSERT INTO timer (timer_id, execution_id, scope_id, kind, due_at, idempotency_key) \
         SELECT id, execution_id, scope_id, 'bench', \
           timestamptz 'epoch' + ($1::bigint + (n * ($3::numeric / $4))::bigint) * interval '1 microsecond', \
           id::text \
         FROM ( \
           SELECT gen_random_uuid() AS id, s.execution_id, s.scope_id, \
             row_number() OVER (ORDER BY s.scope_id, k) AS n \
           FROM scope s CROSS JOIN generate_series(1, $2) AS k \
         ) t",
    )
    .bind(first.as_microsecond())
    .bind(i32::try_from(options.timers_per_execution)?)
    .bind(spread_micros)
    .bind(total.max(1))
    .execute(owner.pool())
    .await?;
    sqlx::query("ANALYZE timer").execute(owner.pool()).await?;
    let armed: i64 = sqlx::query_scalar("SELECT count(*) FROM timer")
        .fetch_one(owner.pool())
        .await?;
    println!(
        "armed {armed} timers over {} executions",
        options.executions
    );
    Ok(armed)
}

/// Times `samples` leaves of a fresh scope holding `arms` armed timers.
pub(super) async fn leave(
    store: &Store,
    arms: usize,
    samples: usize,
) -> Result<Leave, CoreBenchError> {
    let ids =
        sqlx::query_scalar::<_, Uuid>("SELECT execution_id FROM work_plan_execution LIMIT $1")
            .bind(i64::try_from(samples)?)
            .fetch_all(store.pool())
            .await?;
    let mut times = Vec::with_capacity(samples);
    for instance in ids {
        let mut tx = store.pool().begin().await?;
        let enclosing = scope::scopes(&mut tx, instance)
            .await?
            .into_iter()
            .find(|row| row.kind == ScopeKind::WorkPlan)
            .map(|row| row.id);
        let opened = scope::open(
            &mut tx,
            &NewScope {
                execution_id: instance,
                kind: ScopeKind::TaskPlan,
                record: random_id()?,
                branch: None,
                enclosing,
            },
        )
        .await?;
        let due: Timestamp = FIRST_BURST.parse()?;
        for n in 0..arms {
            timer::arm(
                &mut tx,
                &NewTimer {
                    execution_id: instance,
                    scope: opened,
                    kind: "leave",
                    due_at: due + SPREAD,
                    rule: None,
                    idempotency_key: &format!("leave-{}-{n}", opened.0),
                },
            )
            .await?;
        }
        tx.commit().await?;
        let started = Instant::now();
        let mut tx = store.pool().begin().await?;
        scope::leave(&mut tx, opened, 0, 1).await?;
        tx.commit().await?;
        times.push(started.elapsed());
    }
    times.sort_unstable();
    let p50_millis = times
        .get(times.len().saturating_sub(1).div_euclid(2))
        .map_or(0, Duration::as_millis);
    let max_millis = times.last().map_or(0, Duration::as_millis);
    println!("leave of {arms} arms: p50 {p50_millis} ms, max {max_millis} ms");
    Ok(Leave {
        arms,
        samples,
        p50_millis,
        max_millis,
    })
}
