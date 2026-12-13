// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution core benchmark (#429): `serve`'s scheduler on two replicas
//! sharing one PostgreSQL store over verified TLS, at the reference load of
//! 50,000 executions and 500,000 armed timers (`docs/architecture.md`
//! sections 7.5, 8.3 and 25.4), with synthetic data only.
//!
//! Each replica is a `Scheduler` over a pool of its own, firing through an
//! effect that logs every firing in the claim's transaction. A burst of
//! 5,000 timers due in the same second measures the claim rate and the lag
//! from the burst's instant to each firing. A second burst kills one replica
//! halfway, by aborting its loop and closing its pool, and the run fails
//! unless every timer of the burst fired exactly once. Leaving a scope that
//! holds 1, 100 and 1,000 armed timers is timed through `scope::leave`. The
//! performer transitions, the callback match and the worklist query wait on
//! the execution records (#57), the callbacks (#83) and the worklist (#80);
//! the results name them as pending.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrohealth_openpgp_pq::key::Key;
use ferrotask_server::config::keys::JournalKey;
use ferrotask_server::journal::Lane;
use ferrotask_server::scheduler::{EffectError, EffectFuture, Scheduler, TimerEffect};
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::scope::{self, NewScope, ScopeKind};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::store::{Store, migrate};
use ferrotask_store::timer::{self, ClaimInstant, DueTimer, NewTimer};
use ferrotask_testkit::containers::{Postgres, postgres};
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use serde_json::value::RawValue;
use sqlx::PgConnection;
use tokio::sync::watch;
use uuid::Uuid;

use crate::Output;
use crate::history::{BenchError, connect, instances, login, options};

/// The instant the first burst is due: far past the database clock of any
/// run, so only the instants the replicas are driven at make a timer due.
const FIRST_BURST: &str = "2031-01-06T08:00:00Z";

/// The span the timers outside the bursts are spread over.
const SPREAD: SignedDuration = SignedDuration::from_hours(24);

/// How often the kill watch counts the second burst's firings.
const WATCH_INTERVAL: Duration = Duration::from_millis(20);

/// The execution core benchmark's settings.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    #[command(flatten)]
    output: Output,
    /// The work plan executions, one work plan scope each.
    #[arg(long, default_value_t = 50_000)]
    executions: usize,
    /// The timers armed in each execution's scope.
    #[arg(long, default_value_t = 10)]
    timers_per_execution: usize,
    /// The timers of each burst, due in the same second.
    #[arg(long, default_value_t = 5_000)]
    burst: usize,
    /// The armed timers of each scope the leave measure leaves.
    #[arg(long, value_delimiter = ',', default_value = "1,100,1000")]
    arms: Vec<usize>,
    /// The leaves timed at each arm count.
    #[arg(long, default_value_t = 5)]
    leaves: usize,
}

/// A run that failed before it measured, or a run whose timers did not fire
/// exactly once.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CoreBenchError {
    /// A container, a store or a setup statement failed.
    #[error(transparent)]
    Bench(#[from] BenchError),
    /// A statement failed.
    #[error("a statement failed")]
    Sql(#[from] sqlx::Error),
    /// The settings did not seed.
    #[error("the settings did not seed")]
    Settings(#[from] ferrotask_server::settings::migrate::MigrateError),
    /// A run key was not generated.
    #[error("a run key was not generated")]
    Generate(#[from] ferrohealth_openpgp_pq::error::Error),
    /// A run key did not unlock as the server reads it.
    #[error("a run key did not unlock")]
    Unlock(#[from] ferrotask_server::config::error::Error),
    /// A scope did not open or leave.
    #[error("a scope did not open or leave")]
    Scope(#[from] scope::ScopeError),
    /// A timer did not arm.
    #[error("a timer did not arm")]
    Timer(#[from] timer::TimerError),
    /// An instant did not read.
    #[error("an instant did not read")]
    Instant(#[from] jiff::Error),
    /// A replica task failed.
    #[error("a replica task failed")]
    Join(#[from] tokio::task::JoinError),
    /// A count is out of range.
    #[error("a count is out of range")]
    Range(#[from] std::num::TryFromIntError),
    /// The results did not encode.
    #[error("the results did not encode")]
    Encode(#[from] serde_json::Error),
    /// The results file was not written.
    #[error("the results file was not written")]
    Io(#[from] std::io::Error),
    /// The settings name a count of zero, or more burst timers than armed.
    #[error("the counts must be at least 1 and two bursts fit in the armed timers")]
    Options,
}

/// The first burst.
#[derive(Debug, Serialize)]
struct Burst {
    timers: i64,
    fired: i64,
    claims_per_second: i64,
    lag_p50_millis: i64,
    lag_p99_millis: i64,
    lag_max_millis: i64,
}

/// The second burst, one replica killed halfway.
#[derive(Debug, Serialize)]
struct Kill {
    timers: i64,
    killed_after: i64,
    fired_once: i64,
    fired_twice: i64,
    never: i64,
}

/// Leaving scopes of one arm count.
#[derive(Debug, Serialize)]
struct Leave {
    arms: usize,
    samples: usize,
    p50_millis: u128,
    max_millis: u128,
}

/// A measure of the issue that waits on another.
#[derive(Debug, Serialize)]
struct Pending {
    measure: &'static str,
    issue: u32,
}

/// The results file.
#[derive(Debug, Serialize)]
struct Results {
    benchmark: &'static str,
    executions: usize,
    armed_timers: i64,
    replicas: u32,
    burst: Burst,
    kill: Kill,
    scope_leave: Vec<Leave>,
    pending: Vec<Pending>,
}

/// The effect that logs each firing in the claim's transaction, so a timer
/// fired twice or never shows in the log.
#[derive(Debug)]
struct Logged {
    claimant: String,
}

impl TimerEffect for Logged {
    fn fire<'a>(
        &'a self,
        tx: &'a mut PgConnection,
        due: &'a DueTimer,
        _at: ClaimInstant,
    ) -> EffectFuture<'a> {
        Box::pin(async move {
            sqlx::query("INSERT INTO bench_firing (timer_id, claimant) VALUES ($1, $2)")
                .bind(due.id.0)
                .bind(&self.claimant)
                .execute(&mut *tx)
                .await
                .map_err(|error| EffectError(Box::new(error)))?;
            RawValue::from_string(r#"{"bench":true}"#.to_owned())
                .map_err(|error| EffectError(Box::new(error)))
        })
    }
}

/// One replica: its pool and its scheduler.
struct Replica {
    store: Store,
    scheduler: Arc<Scheduler>,
}

/// A replica over a pool of its own, as one `serve` process holds.
async fn replica(postgres: &Postgres, name: &str, sink: &Path) -> Result<Replica, CoreBenchError> {
    let store = connect(postgres, "ferrotask_application_bench", 4).await?;
    let signer = Arc::new(JournalKey::from_key(&Key::generate(&[
        "FerroTASK bench journal <journal@ferrotask.invalid>",
    ])?)?);
    let lane = Lane::new(store.clone(), Sink::File(FileSink::new(sink)), signer);
    let effect: Arc<dyn TimerEffect> = Arc::new(Logged {
        claimant: name.to_owned(),
    });
    let scheduler = Scheduler::new(
        store.clone(),
        SettingsCache::new(store.clone()),
        lane,
        name.to_owned(),
        effect,
    );
    Ok(Replica {
        store,
        scheduler: Arc::new(scheduler),
    })
}

/// Ticks `scheduler` at `at` until a tick fires nothing or `stop` is set.
async fn drain(scheduler: Arc<Scheduler>, at: Timestamp, stop: watch::Receiver<bool>) {
    loop {
        let tick = scheduler.tick(ClaimInstant::At(at), &stop).await;
        if tick.fired.is_empty() || *stop.borrow() {
            return;
        }
    }
}

/// The 50,000 work plan executions with one work plan scope each, and their timers:
/// the first burst at [`FIRST_BURST`], the second a second later, and the
/// rest spread over the next [`SPREAD`]. Written in bulk by the owner, as
/// setup; the measures run the store's own code.
async fn arm_all(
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
    let burst = i64::try_from(options.burst)?;
    let rest = (total - 2 * burst).max(1);
    let spread_micros = i64::try_from(SPREAD.as_micros())?;
    sqlx::query(
        "INSERT INTO timer (timer_id, execution_id, scope_id, kind, due_at, idempotency_key) \
         SELECT id, execution_id, scope_id, 'bench', \
           timestamptz 'epoch' + ($1::bigint + CASE \
             WHEN n <= $3 THEN 0 \
             WHEN n <= 2 * $3 THEN 1000000 \
             ELSE 60000000 + ((n - 2 * $3) * ($4::numeric / $5))::bigint END) * interval '1 microsecond', \
           id::text \
         FROM ( \
           SELECT gen_random_uuid() AS id, s.execution_id, s.scope_id, \
             row_number() OVER (ORDER BY s.scope_id, k) AS n \
           FROM scope s CROSS JOIN generate_series(1, $2) AS k \
         ) t",
    )
    .bind(first.as_microsecond())
    .bind(i32::try_from(options.timers_per_execution)?)
    .bind(burst)
    .bind(spread_micros)
    .bind(rest)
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

/// Fires the burst due at `at` on both replicas and measures it.
async fn burst(
    owner: &Store,
    replicas: &[Replica; 2],
    at: Timestamp,
) -> Result<Burst, CoreBenchError> {
    let started: Timestamp = sqlx::query_scalar::<_, i64>(
        "SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint",
    )
    .fetch_one(owner.pool())
    .await
    .map(Timestamp::from_microsecond)??;
    let (_stop, running) = watch::channel(false);
    let [one, other] = replicas;
    tokio::join!(
        drain(Arc::clone(&one.scheduler), at, running.clone()),
        drain(Arc::clone(&other.scheduler), at, running)
    );
    let (timers, fired, p50, p99, max, claims_per_second): (i64, i64, i64, i64, i64, i64) =
        sqlx::query_as(
            "SELECT count(*), count(fired_at), \
               coalesce(round(percentile_cont(0.5) WITHIN GROUP (ORDER BY lag))::bigint, 0), \
               coalesce(round(percentile_cont(0.99) WITHIN GROUP (ORDER BY lag))::bigint, 0), \
               coalesce(round(max(lag))::bigint, 0), \
               coalesce(round(count(fired_at) * 1000 / nullif(max(lag), 0))::bigint, 0) \
             FROM (SELECT fired_at, (extract(epoch FROM fired_at - \
                     (timestamptz 'epoch' + $2 * interval '1 microsecond')) * 1000)::float8 AS lag \
                   FROM timer WHERE due_at = timestamptz 'epoch' + $1 * interval '1 microsecond') b",
        )
        .bind(at.as_microsecond())
        .bind(started.as_microsecond())
        .fetch_one(owner.pool())
        .await?;
    let burst = Burst {
        timers,
        fired,
        claims_per_second,
        lag_p50_millis: p50,
        lag_p99_millis: p99,
        lag_max_millis: max,
    };
    println!(
        "burst: {fired} of {timers} fired at {claims_per_second}/s, lag p50 {} ms, p99 {} ms, max {} ms",
        burst.lag_p50_millis, burst.lag_p99_millis, burst.lag_max_millis
    );
    Ok(burst)
}

/// Fires the burst due at `at` on both replicas, kills the first once half
/// of it has fired, and counts each timer's firings.
async fn kill(
    owner: &Store,
    replicas: [Replica; 2],
    at: Timestamp,
) -> Result<Kill, CoreBenchError> {
    let [one, other] = replicas;
    let timers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM timer WHERE due_at = timestamptz 'epoch' + $1 * interval '1 microsecond'",
    )
    .bind(at.as_microsecond())
    .fetch_one(owner.pool())
    .await?;
    let (stop_one, running_one) = watch::channel(false);
    let (_stop_other, running_other) = watch::channel(false);
    let first = tokio::spawn(drain(Arc::clone(&one.scheduler), at, running_one));
    let second = tokio::spawn(drain(Arc::clone(&other.scheduler), at, running_other));
    let count = "SELECT count(*) FROM bench_firing f JOIN timer t USING (timer_id) \
                 WHERE t.due_at = timestamptz 'epoch' + $1 * interval '1 microsecond'";
    let killed_after = loop {
        let fired: i64 = sqlx::query_scalar(count)
            .bind(at.as_microsecond())
            .fetch_one(owner.pool())
            .await?;
        if fired * 2 >= timers || first.is_finished() {
            first.abort();
            let _sent = stop_one.send(true);
            one.store.pool().close().await;
            break fired;
        }
        tokio::time::sleep(WATCH_INTERVAL).await;
    };
    // NOTE: no specification governs this: our own design; an aborted loop
    // is the replica's process dying, its pool closed as the server ends it.
    let _aborted = first.await;
    second.await?;
    drain(Arc::clone(&other.scheduler), at, watch::channel(false).1).await;
    let (fired_once, fired_twice, never): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE n = 1), count(*) FILTER (WHERE n > 1), count(*) FILTER (WHERE n = 0) \
         FROM (SELECT t.timer_id, count(f.timer_id) AS n FROM timer t \
               LEFT JOIN bench_firing f USING (timer_id) \
               WHERE t.due_at = timestamptz 'epoch' + $1 * interval '1 microsecond' \
               GROUP BY t.timer_id) c",
    )
    .bind(at.as_microsecond())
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

/// Times `samples` leaves of a fresh scope holding `arms` armed timers.
async fn leave(store: &Store, arms: usize, samples: usize) -> Result<Leave, CoreBenchError> {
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
                record: Uuid::new_v4(),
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

/// The measures of #429 that wait on another issue.
fn pending() -> Vec<Pending> {
    vec![
        Pending {
            measure: "transitions_per_second",
            issue: 57,
        },
        Pending {
            measure: "callback_match_p99",
            issue: 83,
        },
        Pending {
            measure: "worklist_query_p99",
            issue: 80,
        },
    ]
}

/// Runs the benchmark and writes its results; `false` when a timer of the
/// killed burst fired twice or never.
///
/// # Errors
///
/// Returns [`CoreBenchError`] when a container, a statement or a measure
/// fails.
pub(crate) async fn run(options_in: &Options) -> Result<bool, CoreBenchError> {
    if options_in.executions == 0
        || options_in.timers_per_execution == 0
        || options_in.burst == 0
        || options_in.leaves == 0
        || options_in.arms.contains(&0)
        || options_in.burst.saturating_mul(2)
            > options_in
                .executions
                .saturating_mul(options_in.timers_per_execution)
    {
        return Err(CoreBenchError::Options);
    }
    let postgres = postgres().await.map_err(BenchError::from)?;
    let owner_options = options(&postgres, &postgres.url()).map_err(BenchError::from)?;
    migrate(&owner_options).await.map_err(BenchError::from)?;
    let owner = Store::connect(&owner_options, 4)
        .await
        .map_err(BenchError::from)?;
    let application = login(&postgres, &owner, "ferrotask_application", 2).await?;
    let sink = std::env::temp_dir().join(format!("ferrotask-bench-core-{}", std::process::id()));
    std::fs::create_dir_all(&sink)?;
    let signer = Arc::new(JournalKey::from_key(&Key::generate(&[
        "FerroTASK bench journal <journal@ferrotask.invalid>",
    ])?)?);
    let owner_lane = Lane::new(owner.clone(), Sink::File(FileSink::new(&sink)), signer);
    ferrotask_server::settings::migrate::run(&owner, &owner_lane).await?;
    sqlx::raw_sql(
        "CREATE TABLE bench_firing (timer_id uuid NOT NULL, claimant text NOT NULL); \
         GRANT INSERT, SELECT ON bench_firing TO ferrotask_application",
    )
    .execute(owner.pool())
    .await?;
    let first: Timestamp = FIRST_BURST.parse()?;
    let armed = arm_all(&owner, options_in, first).await?;
    let replicas = [
        replica(&postgres, "replica-1", &sink).await?,
        replica(&postgres, "replica-2", &sink).await?,
    ];
    let burst = Box::pin(burst(&owner, &replicas, first)).await?;
    let kill = kill(&owner, replicas, first + SignedDuration::from_secs(1)).await?;
    let mut scope_leave = Vec::with_capacity(options_in.arms.len());
    for &arms in &options_in.arms {
        scope_leave.push(leave(&application, arms, options_in.leaves).await?);
    }
    let exactly_once = kill.fired_twice == 0 && kill.never == 0 && kill.fired_once == kill.timers;
    let results = Results {
        benchmark: "core",
        executions: options_in.executions,
        armed_timers: armed,
        replicas: 2,
        burst,
        kill,
        scope_leave,
        pending: pending(),
    };
    write(&options_in.output.out, &results)?;
    std::fs::remove_dir_all(&sink)?;
    if !exactly_once {
        eprintln!("a timer of the killed burst fired twice or never");
    }
    Ok(exactly_once)
}

fn write(path: &Path, results: &Results) -> Result<(), CoreBenchError> {
    let mut text = serde_json::to_string_pretty(results)?;
    text.push('\n');
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)?;
    Ok(())
}
