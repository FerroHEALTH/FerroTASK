// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution core benchmark (#429): `serve`'s scheduler on two replicas
//! sharing one PostgreSQL store over verified TLS, at the reference load of
//! 50,000 executions and 500,000 armed timers (`docs/architecture.md`
//! sections 7.5, 8.3 and 25.4), with synthetic data only.
//!
//! Each replica is a `Scheduler` over a pool of its own, run as `serve`
//! runs it (`Scheduler::run`, by the database clock), firing through the
//! production effect after a log of every firing in the claim's
//! transaction. A burst of 5,000 executions whose timeouts are all due
//! measures the claim rate, the lag from the start of the loops to each
//! firing and the statements per firing (`pg_stat_statements`). A second
//! burst kills one replica halfway, by aborting its loop and closing its
//! pool, and the run fails unless every timer of the burst fired exactly
//! once. Leaving a scope that
//! holds 1, 100 and 1,000 armed timers is timed through `scope::leave`. The
//! performer transitions, the callback match and the worklist query wait on
//! the execution records (#57), the callbacks (#83) and the worklist (#80);
//! the results name them as pending.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrohealth_openpgp_pq::key::Key;
use ferrohealth_secret::secret_url::SecretUrl;
use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::adapter::{Config, client_tls};
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::phase::Create;
use ferrotask_server::audit::Recording;
use ferrotask_server::audit::cdr::Recorder;
use ferrotask_server::config::audit::AuditSection;
use ferrotask_server::config::keys::JournalKey;
use ferrotask_server::journal::Lane;
use ferrotask_server::scheduler::{
    Applied, EffectError, EffectFuture, FetchFuture, Scheduler, Service, TimerEffect,
};
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::executor;
use ferrotask_store::scope::{self, NewScope, ScopeKind};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::store::{Store, migrate};
use ferrotask_store::subject;
use ferrotask_store::timer::{self, ClaimInstant, DueTimer, NewTimer};
use ferrotask_store::transition::Recording as StoreRecording;
use ferrotask_testkit::containers::{Postgres, postgres};
use jiff::{SignedDuration, Timestamp};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde::Serialize;
use sqlx::PgConnection;
use tokio::sync::watch;
use uuid::Uuid;

use crate::Output;
use crate::history::{BenchError, connect, instances, login, options};

/// The instant the armed timers outside the bursts start at: far past the
/// database clock of any run, so none of them is due while it runs.
const FIRST_BURST: &str = "2031-01-06T08:00:00Z";

/// The span the timers outside the bursts are spread over.
const SPREAD: SignedDuration = SignedDuration::from_hours(24);

/// How often the kill watch counts the second burst's firings.
const WATCH_INTERVAL: Duration = Duration::from_millis(20);

/// The tasks that create and activate a burst's executions side by side.
const SEED_WORKERS: usize = 16;

/// The longest a burst may take to fire before the run fails.
const BURST_BUDGET: Duration = Duration::from_secs(600);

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
    /// The service identity's port did not build.
    #[error("the service identity's CDR port did not build")]
    Service(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A burst execution was not created or activated.
    #[error("a burst execution was not seeded")]
    Seed(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A burst did not fire within its budget.
    #[error("a burst did not fire within its budget")]
    Budget,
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
    statements_per_firing: i64,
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

/// The effect `serve` fires with, logging each firing in the claim's
/// transaction first, so a timer fired twice or never shows in the log.
struct Logged {
    claimant: String,
    applied: Applied,
}

impl std::fmt::Debug for Logged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Logged")
            .field("claimant", &self.claimant)
            .finish_non_exhaustive()
    }
}

impl TimerEffect for Logged {
    fn fire<'a>(
        &'a self,
        tx: &'a mut PgConnection,
        due: &'a DueTimer,
        batch: &'a [Uuid],
        at: ClaimInstant,
    ) -> EffectFuture<'a> {
        Box::pin(async move {
            sqlx::query("INSERT INTO bench_firing (timer_id, claimant) VALUES ($1, $2)")
                .bind(due.id.0)
                .bind(&self.claimant)
                .execute(&mut *tx)
                .await
                .map_err(|error| EffectError(Box::new(error)))?;
            self.applied.fire(tx, due, batch, at).await
        })
    }

    fn waiting(&self) -> usize {
        self.applied.waiting()
    }

    fn fetch(&self) -> FetchFuture<'_> {
        self.applied.fetch()
    }

    fn forget(&self) {
        self.applied.forget();
    }
}

/// What every replica shares: the run's keys, its sink and the service
/// identity's CDR port.
struct Shared {
    kek: Arc<Kek>,
    sink: std::path::PathBuf,
    service: Service,
}

/// One replica: its pool and its scheduler.
struct Replica {
    store: Store,
    scheduler: Scheduler,
}

/// A replica over a pool of its own, as one `serve` process holds,
/// applying each timer's production effect.
async fn replica(
    postgres: &Postgres,
    name: &str,
    shared: &Shared,
) -> Result<Replica, CoreBenchError> {
    let store = connect(postgres, "ferrotask_application_bench", 4).await?;
    let signer = Arc::new(JournalKey::from_key(&Key::generate(&[
        "FerroTASK bench journal <journal@ferrotask.invalid>",
    ])?)?);
    let lane = Lane::new(
        store.clone(),
        Sink::File(FileSink::new(&shared.sink)),
        signer,
    );
    let effect: Arc<dyn TimerEffect> = Arc::new(Logged {
        claimant: name.to_owned(),
        applied: Applied::new(
            name,
            Some(Arc::clone(&shared.kek)),
            Some(shared.service.clone()),
        ),
    });
    let scheduler = Scheduler::new(
        store.clone(),
        SettingsCache::new(store.clone()),
        lane,
        name.to_owned(),
        effect,
    );
    Ok(Replica { store, scheduler })
}

/// The service identity over a CDR the burst's effects never call: a
/// timeout that abandons a task reaches nothing the CDR resolves.
fn service(sink: &Path) -> Result<Service, CoreBenchError> {
    let mut audit = AuditSection {
        spool_dir: Some(sink.with_file_name("core-audit-spool")),
        ..AuditSection::default()
    };
    audit.endpoint.url = SecretUrl::new("https://127.0.0.1:9/fhir");
    let resolved = audit
        .resolve()
        .map_err(|error| CoreBenchError::Service(Box::new(error)))?;
    let recording =
        Recording::open(&resolved).map_err(|error| CoreBenchError::Service(Box::new(error)))?;
    let recorder = Recorder::new(
        recording.log().clone(),
        ferrotask_server::audit::system("ferrotask-bench"),
        || None,
    );
    let config = Config::new(
        client_tls(rustls::RootCertStore::empty())
            .map_err(|error| CoreBenchError::Service(Box::new(error)))?,
    );
    let token = ServiceToken::new(ClientCredentials::new(
        Endpoint::Token(
            url::Url::parse("https://127.0.0.1:9/token")
                .map_err(|error| CoreBenchError::Service(Box::new(error)))?,
        ),
        "ferrotask-bench".to_owned(),
        "bench".to_owned().into(),
    ))
    .map_err(|error| CoreBenchError::Service(Box::new(error)))?;
    let base = url::Url::parse("https://127.0.0.1:9/openehr/v1")
        .map_err(|error| CoreBenchError::Service(Box::new(error)))?;
    let cdr = ServiceCdr::new(&config, move || Some(base.clone()), token)
        .map_err(|error| CoreBenchError::Service(Box::new(error)))?;
    Ok(Service::new("ferrotask-bench".to_owned(), cdr, &recorder))
}

/// The work plan each burst execution runs: one task whose timeout
/// abandons it a minute after it is reached, which ends the plan and the
/// execution, the engine's moves a fired timer makes in production.
fn burst_plan() -> Result<WorkPlan, CoreBenchError> {
    Ok(serde_json::from_value(serde_json::json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.bench_burst.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Burst"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "subject_kind": "individual",
        "plans": [{
            "_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "sequential", "join": "all",
                "members": [{
                    "_type": "PERFORMABLE_TASK", "id": "t1", "archetype_node_id": "id9",
                    "name": {"_type": "DV_TEXT", "value": "t1"}, "required": true,
                    "timeout": {
                        "_type": "TIMEOUT_SPEC",
                        "after": {"_type": "Iso8601_duration", "value": "PT1M"},
                        "outcome": "abandon"
                    }
                }]
            }
        }]
    }))?)
}

/// Registers `plan` as an approved artefact and returns its content hash
/// in hexadecimal.
async fn burst_artefact(owner: &Store, plan: &WorkPlan) -> Result<String, CoreBenchError> {
    let canonical = serde_json::to_vec(plan)?;
    let hash: Vec<u8> = sqlx::query_scalar(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256($1), 'tp', 'bench-burst', '1.0.0', $1, ARRAY['bench'], 'bench', decode(repeat('ee', 32), 'hex')) \
         ON CONFLICT (content_hash) DO UPDATE SET declared_id = excluded.declared_id RETURNING content_hash",
    )
    .bind(&canonical)
    .fetch_one(owner.pool())
    .await?;
    sqlx::query(
        "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
         SELECT $1, 'approved', 'approver', 'clinical-approver', 'bench', 'bench', '{}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[] \
         WHERE NOT EXISTS (SELECT FROM approval WHERE artefact_hash = $1)",
    )
    .bind(&hash)
    .execute(owner.pool())
    .await?;
    Ok(hex::encode(hash))
}

/// Creates and activates `count` executions of `plan` at `activated`, each
/// for an EHR of its own sealed under that EHR's key, on `workers` tasks,
/// and records them as burst `burst`; their timeouts are due a minute
/// after `activated`.
async fn seed_burst(
    seeding: &Seeding,
    count: usize,
    activated: Timestamp,
    burst: i32,
) -> Result<(), CoreBenchError> {
    let started = Instant::now();
    let at = Arc::new(activated.to_string());
    let mut workers = tokio::task::JoinSet::new();
    let per = count.div_ceil(SEED_WORKERS);
    for worker in 0..SEED_WORKERS {
        let take = per.min(count.saturating_sub(worker * per));
        let seeding = seeding.clone();
        let at = Arc::clone(&at);
        workers.spawn(async move {
            let mut ids = Vec::with_capacity(take);
            for _ in 0..take {
                ids.push(seed_one(&seeding, &at).await?);
            }
            Ok::<_, CoreBenchError>(ids)
        });
    }
    let mut ids = Vec::with_capacity(count);
    while let Some(joined) = workers.join_next().await {
        ids.extend(joined??);
    }
    sqlx::query("INSERT INTO bench_burst (execution_id, burst) SELECT unnest($1::uuid[]), $2")
        .bind(&ids)
        .bind(burst)
        .execute(seeding.owner.pool())
        .await?;
    println!(
        "seeded burst {burst}: {} executions in {:.1} s",
        ids.len(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// What seeding a burst reads.
#[derive(Clone)]
struct Seeding {
    owner: Store,
    application: Store,
    plan: Arc<WorkPlan>,
    hash: Arc<str>,
    kek: Arc<Kek>,
    lookup: Arc<LookupKeys>,
}

/// Creates and activates one execution of the burst plan at `at`.
async fn seed_one(seeding: &Seeding, at: &str) -> Result<Uuid, CoreBenchError> {
    let id = Uuid::new_v4();
    let ehr = Uuid::new_v4().to_string();
    let key = subject::key_for(
        seeding.application.pool(),
        &ehr,
        &seeding.lookup,
        &seeding.kek,
    )
    .await
    .map_err(|error| CoreBenchError::Seed(Box::new(error)))?;
    let recording = StoreRecording {
        data_category: "default",
        subject: Some(&key),
        service: Some("ferrotask-bench"),
    };
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let at = Iso8601DateTime {
        value: at.to_owned(),
    };
    let act = || Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let person = PartyProxy::PartySelf(PartySelf { external_ref: None });
    executor::create(
        seeding.application.pool(),
        &Create {
            definition: &seeding.plan,
            content_hash: &seeding.hash,
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &person,
            ehr_id: Some(
                HierObjectId::new(&ehr).map_err(|error| CoreBenchError::Seed(Box::new(error)))?,
            ),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters: &[],
            uid: id.into(),
            history_head: Uuid::nil().into(),
            act: act(),
        },
        recording,
    )
    .await
    .map_err(|error| CoreBenchError::Seed(Box::new(error)))?;
    executor::activate(
        seeding.application.pool(),
        &ferrotask_testkit::cdr::FixtureCdr::default(),
        id,
        None,
        &seeding.plan,
        act(),
        recording,
    )
    .await
    .map_err(|error| CoreBenchError::Seed(Box::new(error)))?;
    Ok(id)
}

/// The database clock's instant.
async fn database_now(store: &Store) -> Result<Timestamp, CoreBenchError> {
    let micros: i64 =
        sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
            .fetch_one(store.pool())
            .await?;
    Ok(Timestamp::from_microsecond(micros)?)
}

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
async fn burst(owner: &Store, replicas: [Replica; 2]) -> Result<Burst, CoreBenchError> {
    let timers: i64 = sqlx::query_scalar("SELECT count(*) FROM bench_burst WHERE burst = 1")
        .fetch_one(owner.pool())
        .await?;
    sqlx::query("SELECT pg_stat_statements_reset()")
        .execute(owner.pool())
        .await?;
    let started = database_now(owner).await?;
    let (stop, running) = watch::channel(false);
    let loops: Vec<_> = replicas
        .into_iter()
        .map(|replica| tokio::spawn(replica.scheduler.run(running.clone())))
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
async fn kill(owner: &Store, replicas: [Replica; 2]) -> Result<Kill, CoreBenchError> {
    let [one, other] = replicas;
    let timers: i64 = sqlx::query_scalar("SELECT count(*) FROM bench_burst WHERE burst = 2")
        .fetch_one(owner.pool())
        .await?;
    let (stop, running) = watch::channel(false);
    let killed_pool = one.store.clone();
    let first = tokio::spawn(one.scheduler.run(running.clone()));
    let second = tokio::spawn(other.scheduler.run(running));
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
    sqlx::raw_sql(
        "CREATE EXTENSION IF NOT EXISTS pg_stat_statements; \
         CREATE TABLE bench_burst (execution_id uuid PRIMARY KEY, burst integer NOT NULL); \
         GRANT SELECT ON bench_burst TO ferrotask_application",
    )
    .execute(owner.pool())
    .await?;
    let first: Timestamp = FIRST_BURST.parse()?;
    let armed = arm_all(&owner, options_in, first).await?;
    let kek = Arc::new(
        Kek::new("kek-bench", &[0x4b; 32])
            .map_err(|error| CoreBenchError::Seed(Box::new(error)))?,
    );
    let lookup = Arc::new(
        LookupKey::new("lookup-bench", &[0x6c; 32])
            .and_then(|key| LookupKeys::new(vec![key]))
            .map_err(|error| CoreBenchError::Seed(Box::new(error)))?,
    );
    let plan = burst_plan()?;
    let seeding = Seeding {
        hash: Arc::from(burst_artefact(&owner, &plan).await?),
        owner: owner.clone(),
        application: application.clone(),
        plan: Arc::new(plan),
        kek: Arc::clone(&kek),
        lookup,
    };
    let shared = Shared {
        service: service(&sink)?,
        kek,
        sink: sink.clone(),
    };
    // NOTE: no specification governs this: our own design; activated two minutes ago, each timeout is due already.
    let activated = database_now(&owner).await? - SignedDuration::from_mins(2);
    seed_burst(&seeding, options_in.burst, activated, 1).await?;
    let replicas = [
        replica(&postgres, "replica-1", &shared).await?,
        replica(&postgres, "replica-2", &shared).await?,
    ];
    let burst = burst(&owner, replicas).await?;
    let activated = database_now(&owner).await? - SignedDuration::from_mins(2);
    seed_burst(&seeding, options_in.burst, activated, 2).await?;
    let replicas = [
        replica(&postgres, "replica-3", &shared).await?,
        replica(&postgres, "replica-4", &shared).await?,
    ];
    let kill = kill(&owner, replicas).await?;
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
