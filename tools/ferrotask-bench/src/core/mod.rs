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
//! run also fails when the first burst's lag p99 reaches 3 s, the
//! scheduler's time gate of the perf gate (#97).

use phases::arm_all;
use phases::burst;
use phases::kill;
use phases::leave;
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
use ferrotask_store::clock;
use ferrotask_store::executor;
use ferrotask_store::scope::{self};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, random_id};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::store::{Store, migrate};
use ferrotask_store::subject;
use ferrotask_store::subject::Keyring;
use ferrotask_store::timer::{self, ClaimInstant, DueTimer};
use ferrotask_store::unit::Kept;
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
use uuid::Uuid;

use crate::Output;
use crate::history::{BenchError, connect, login, options};

mod phases;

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

/// The first burst's lag p99 the run fails at: the scheduler's time gate of
/// the perf gate, on two replicas (#97).
const LAG_P99_MILLIS: i64 = 3_000;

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
    #[error("an id was not drawn")]
    Mint(#[from] ferrotask_store::seal::SealError),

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
        kept: &'a mut Kept,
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
            self.applied.fire(tx, kept, due, batch, at).await
        })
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

/// One replica: its pool, its scheduler and the settings it has read.
struct Replica {
    store: Store,
    scheduler: Scheduler,
    settings: Arc<SettingsCache>,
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
            Some(Keyring::opening(
                store.pool().clone(),
                Arc::clone(&shared.kek),
            )),
            Some(shared.service.clone()),
        ),
    });
    let scheduler = Scheduler::new(store.clone(), lane, name.to_owned(), effect);
    let settings = SettingsCache::new(store.clone());
    settings.refresh().await;
    Ok(Replica {
        store,
        scheduler,
        settings,
    })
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

/// The one task of the work plan each burst execution runs, whose timeout
/// abandons it a minute after it is reached, which ends the plan and the
/// execution, the engine's moves a fired timer makes in production.
const BURST_TASK: &str = r#"{
            "_type": "PERFORMABLE_TASK", "id": "t1", "archetype_node_id": "id9",
            "name": {"_type": "DV_TEXT", "value": "t1"}, "required": true,
            "timeout": {
                "_type": "TIMEOUT_SPEC",
                "after": {"_type": "Iso8601_duration", "value": "PT1M"},
                "outcome": "abandon"
            }
        }"#;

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
    deployed: ferrotask_store::deployment::Deployed,
    kek: Arc<Kek>,
    lookup: Arc<LookupKeys>,
}

/// What seeding the bursts reads: the burst plan registered as an approved
/// artefact, and the run's keys.
async fn seeding(owner: &Store, application: &Store) -> Result<Seeding, CoreBenchError> {
    let kek = Arc::new(
        Kek::new("kek-bench", &[0x4b; 32])
            .map_err(|error| CoreBenchError::Seed(Box::new(error)))?,
    );
    let lookup = Arc::new(
        LookupKey::new("lookup-bench", &[0x6c; 32])
            .and_then(|key| LookupKeys::new(vec![key]))
            .map_err(|error| CoreBenchError::Seed(Box::new(error)))?,
    );
    let plan = crate::definition::one_task_plan(
        "org.example.hospital::openEHR-PROC-WORK_PLAN.bench_burst.v1.0.0",
        "Burst",
        BURST_TASK,
    )?;
    let hash = crate::definition::artefact(owner, &serde_json::to_string(&plan)?)
        .await
        .map_err(|error| CoreBenchError::Seed(Box::new(error)))?;
    let deployed = crate::definition::deployed(owner, &hash)
        .await
        .map_err(|error| CoreBenchError::Seed(Box::new(error)))?;
    Ok(Seeding {
        hash: Arc::from(hash),
        deployed,
        owner: owner.clone(),
        application: application.clone(),
        plan: Arc::new(plan),
        kek,
        lookup,
    })
}

/// Creates and activates one execution of the burst plan at `at`.
async fn seed_one(seeding: &Seeding, at: &str) -> Result<Uuid, CoreBenchError> {
    let id = random_id()?;
    let ehr = random_id()?.to_string();
    let key = subject::key_for(
        seeding.application.pool(),
        &ehr,
        &seeding.lookup,
        &seeding.kek,
    )
    .await
    .map_err(|error| CoreBenchError::Seed(Box::new(error)))?;
    let recording = ferrotask_store::transition::Recording {
        subject: Some(&key),
        service: Some("ferrotask-bench"),
        keyring: None,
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
        &seeding.deployed,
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

/// Runs the benchmark and writes its results; `false` when a timer of the
/// killed burst fired twice or never, or the first burst's lag p99 reached
/// its budget.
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
    let seeding = seeding(&owner, &application).await?;
    let kek = Arc::clone(&seeding.kek);
    let shared = Shared {
        service: service(&sink)?,
        kek,
        sink: sink.clone(),
    };
    // NOTE: no specification governs this: our own design; activated two minutes ago, each timeout is due already.
    let activated = clock::now(owner.pool()).await? - SignedDuration::from_mins(2);
    seed_burst(&seeding, options_in.burst, activated, 1).await?;
    let replicas = [
        replica(&postgres, "replica-1", &shared).await?,
        replica(&postgres, "replica-2", &shared).await?,
    ];
    let burst = Box::pin(burst(&owner, replicas)).await?;
    let activated = clock::now(owner.pool()).await? - SignedDuration::from_mins(2);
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
    let in_budget = burst.lag_p99_millis < LAG_P99_MILLIS;
    let results = Results {
        benchmark: "core",
        executions: options_in.executions,
        armed_timers: armed,
        replicas: 2,
        burst,
        kill,
        scope_leave,
    };
    crate::write::<CoreBenchError>(&options_in.output.out, &results)?;
    std::fs::remove_dir_all(&sink)?;
    if !exactly_once {
        eprintln!("a timer of the killed burst fired twice or never");
    }
    if !in_budget {
        eprintln!("the first burst's lag p99 reached {LAG_P99_MILLIS} ms");
    }
    Ok(exactly_once && in_budget)
}
