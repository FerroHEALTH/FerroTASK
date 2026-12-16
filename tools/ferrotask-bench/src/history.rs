// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution history benchmark (#430): the store's own
//! `history::append_event` and `history::verify` against a fresh
//! PostgreSQL, with synthetic PROC 2.0.0 events only.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_store::history::{self, EventTarget, HistoryError};
use ferrotask_store::store::{Store, StoreError, migrate};
use ferrotask_store::transport::{StoreOptions, TransportError};
use ferrotask_testkit::containers::{HarnessError, Postgres, postgres};
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use serde::Serialize;
use uuid::Uuid;

use crate::jobs::{Checkpoint, Roles, SegmentDelete, anchor_key, checkpoint, segment_delete};
use crate::{APPEND_GROWTH_LIMIT, Output};

/// The history benchmark's settings.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    #[command(flatten)]
    output: Output,
    /// The history lengths at which append latency is measured.
    #[arg(long, value_delimiter = ',', default_value = "1,1000,10000,100000")]
    lengths: Vec<usize>,
    /// The appends measured at each length.
    #[arg(long, default_value_t = 500)]
    samples: usize,
    /// The executions the concurrent appends spread over.
    #[arg(long, default_value_t = 50_000)]
    executions: usize,
    /// The concurrent appenders.
    #[arg(long, default_value_t = 32)]
    workers: usize,
    /// The records the concurrent appends write in all.
    #[arg(long, default_value_t = 60_000)]
    concurrent_records: usize,
    /// The records of the expired chain whose one segment the retention
    /// role deletes.
    #[arg(long, default_value_t = 100_000)]
    segment_records: usize,
}

/// A benchmark run that failed before it measured.
#[derive(Debug, thiserror::Error)]
pub(crate) enum BenchError {
    /// The PostgreSQL container did not start.
    #[error("the PostgreSQL container did not start")]
    Harness(#[from] HarnessError),
    /// A store URL was refused.
    #[error("a store URL was refused")]
    Transport(#[from] TransportError),
    /// The store did not migrate or connect.
    #[error("the store did not migrate or connect")]
    Store(#[from] StoreError),
    /// A setup statement failed.
    #[error("a setup statement failed")]
    Sql(#[from] sqlx::Error),
    /// A history append or verification failed.
    #[error("a history append or verification failed")]
    History(#[from] HistoryError),
    /// The chain did not verify to the expected head.
    #[error("the chain verified to {got:?} records, {want} expected")]
    Verified {
        /// The records the verification reached.
        got: Option<i64>,
        /// The records appended.
        want: usize,
    },
    /// An appender task failed.
    #[error("an appender task failed")]
    Join(#[from] tokio::task::JoinError),
    /// A record or the results did not encode.
    #[error("a record or the results did not encode")]
    Encode(#[from] serde_json::Error),
    /// The results file was not written.
    #[error("the results file was not written")]
    Io(#[from] std::io::Error),
    /// A length list that is not ascending, or no samples.
    #[error("the lengths must ascend from 1 and the samples be at least 1")]
    Settings,
    /// A count or a latency is too large for its column.
    #[error("a count or a latency is out of range")]
    Range(#[from] std::num::TryFromIntError),
    /// A run key was not generated.
    #[error("an id was not drawn")]
    Mint(#[from] ferrotask_store::seal::SealError),

    #[error("a run key was not generated")]
    Generate(#[from] ferrohealth_openpgp_pq::error::Error),
    /// A run key did not unlock as the server reads it.
    #[error("a run key did not unlock")]
    Unlock(#[from] ferrotask_server::config::error::Error),
    /// The signer job failed.
    #[error("the signer job failed")]
    Anchor(#[from] ferrotask_store::anchor::AnchorError),
    /// A synthetic row was not hashed.
    #[error("a synthetic row was not hashed")]
    Chain(#[from] ferrotask_store::chain::ChainError),
    /// The retention setting was not written.
    #[error("the retention setting was not written")]
    Setting(#[from] ferrotask_store::settings::SettingsError),
    /// The signer anchored another number of segments than the one expired.
    #[error("the signer anchored {0} segments, 1 expected")]
    Anchored(usize),
    /// The purge deleted another count than the segment holds.
    #[error("the purge deleted {got} records, {want} expected")]
    Purged {
        /// The records deleted.
        got: u64,
        /// The records the segment holds.
        want: usize,
    },
}

/// Append latency at one history length.
#[derive(Debug, Serialize)]
struct Window {
    length: usize,
    p50_micros: u128,
    p99_micros: u128,
}

/// The concurrent appends across executions.
#[derive(Debug, Serialize)]
struct Concurrent {
    executions: usize,
    workers: usize,
    records: usize,
    records_per_second: u128,
    p99_micros: u128,
}

/// The verification of the long chain from its newest anchor.
#[derive(Debug, Serialize)]
struct Verify {
    records: usize,
    millis: u128,
}

/// The results file.
#[derive(Debug, Serialize)]
struct Results {
    benchmark: &'static str,
    samples: usize,
    append: Vec<Window>,
    append_p99_growth: f64,
    append_p99_growth_limit: f64,
    concurrent: Concurrent,
    verify: Verify,
    checkpoint: Checkpoint,
    segment_delete: SegmentDelete,
}

pub(crate) fn options(postgres: &Postgres, url: &str) -> Result<StoreOptions, TransportError> {
    Ok(
        StoreOptions::from_url("bench.store_url", &SecretUrl::new(url))?
            .with_root_certificate(postgres.ca().as_bytes().to_vec()),
    )
}

/// The store of the group role `role`, through a login made for the run.
pub(crate) async fn login(
    postgres: &Postgres,
    owner: &Store,
    role: &str,
    connections: u32,
) -> Result<Store, BenchError> {
    let login = format!("{role}_bench");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE ROLE {login} LOGIN PASSWORD 'bench' IN ROLE {role}"
    )))
    .execute(owner.pool())
    .await?;
    connect(postgres, &login, connections).await
}

/// A store of its own, a pool apart from every other, through the login
/// [`login`] made for `role` (`{role}_bench`).
pub(crate) async fn connect(
    postgres: &Postgres,
    login: &str,
    connections: u32,
) -> Result<Store, BenchError> {
    let url = postgres.url();
    let rest = url.split_once('@').map_or(url.as_str(), |(_, rest)| rest);
    let url = format!("postgres://{login}:bench@{rest}");
    Ok(Store::connect(&options(postgres, &url)?, connections).await?)
}

/// Makes `count` active plan instances of one synthetic artefact and returns
/// their ids.
pub(crate) async fn instances(owner: &Store, count: usize) -> Result<Vec<Uuid>, BenchError> {
    sqlx::query(
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256('\\x7b7d'::bytea), 'tp', 'bench-plan', '1.0.0', '\\x7b7d', ARRAY['bench'], 'bench', decode(repeat('ee', 32), 'hex')) \
         ON CONFLICT DO NOTHING",
    )
    .execute(owner.pool())
    .await?;
    let hash: Vec<u8> = sqlx::query_scalar("SELECT sha256('\\x7b7d'::bytea)")
        .fetch_one(owner.pool())
        .await?;
    sqlx::query(crate::definition::DEPLOY)
        .bind(hash)
        .execute(owner.pool())
        .await?;
    let count = i64::try_from(count)?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, \
         deployment_id, deployment_version, data_category) \
         SELECT gen_random_uuid(), sha256('\\x7b7d'::bytea), 'group', 'active', '{}', \
         (SELECT deployment_id FROM deployment WHERE artefact_hash = sha256('\\x7b7d'::bytea) LIMIT 1), 1, 'local|default' \
         FROM generate_series(1, $1) RETURNING execution_id",
    )
    .bind(count)
    .fetch_all(owner.pool())
    .await?;
    Ok(ids)
}

/// A synthetic task transition, the event every append writes with its
/// sequence number.
type Record = TaskTransitionEvent;

#[expect(
    clippy::disallowed_types,
    reason = "the benchmark's fixtures are canonical JSON"
)]
fn record() -> Record {
    TaskTransitionEvent {
        sequence: 1,
        time: Iso8601DateTime {
            value: "2026-12-10T09:30:00Z".to_owned(),
        },
        source: EventSource::System,
        actor: None,
        reason: None,
        comment: None,
        authorisation: None,
        target: Some(Uuid::from_u128(0x0b0b).into()),
        change: Some(Box::new(serde_json::json!({
            "_type": "TASK_EXECUTION",
            "state": TaskState::Completed.as_str(),
        }))),
        cleared: None,
        transition: TaskTransition::Finish,
        proposal: None,
    }
}

/// One append in its own transaction, as a transition commits it; returns
/// its latency.
async fn append(store: &Store, instance: Uuid, record: &Record) -> Result<Duration, BenchError> {
    let started = Instant::now();
    let mut tx = store.pool().begin().await?;
    history::append_event(
        &mut tx,
        EventTarget {
            instance_id: instance,
            data_category: history::Category::Named("default"),
            subject: None,
        },
        |sequence| {
            ExecutionEvent::from(TaskTransitionEvent {
                sequence,
                ..record.clone()
            })
        },
    )
    .await?;
    tx.commit().await?;
    Ok(started.elapsed())
}

/// The `percent` percentile of `samples`, nearest rank.
fn percentile(samples: &mut [Duration], percent: usize) -> u128 {
    samples.sort_unstable();
    let rank = (samples.len() * percent).div_ceil(100).max(1);
    samples.get(rank - 1).map_or(0, Duration::as_micros)
}

/// Grows one execution's history through every length and measures the
/// appends at each.
async fn windows(
    store: &Store,
    instance: Uuid,
    record: &Record,
    lengths: &[usize],
    samples: usize,
) -> Result<(Vec<Window>, usize), BenchError> {
    let mut appended = 0usize;
    let mut windows = Vec::new();
    for &length in lengths {
        while appended + 1 < length {
            append(store, instance, record).await?;
            appended += 1;
        }
        let mut measured = Vec::with_capacity(samples);
        for _ in 0..samples {
            measured.push(append(store, instance, record).await?);
            appended += 1;
        }
        let p50_micros = percentile(&mut measured, 50);
        let p99_micros = percentile(&mut measured, 99);
        println!("append at {length}: p50 {p50_micros} us, p99 {p99_micros} us");
        windows.push(Window {
            length,
            p50_micros,
            p99_micros,
        });
    }
    Ok((windows, appended))
}

/// Appends `records` records across `ids` from `workers` concurrent tasks.
async fn concurrent(
    store: &Store,
    ids: Arc<[Uuid]>,
    record: Arc<Record>,
    workers: usize,
    records: usize,
) -> Result<Concurrent, BenchError> {
    let next = Arc::new(AtomicUsize::new(0));
    let started = Instant::now();
    let mut tasks = Vec::with_capacity(workers);
    for _ in 0..workers {
        let (store, ids, record, next) = (
            store.clone(),
            Arc::clone(&ids),
            Arc::clone(&record),
            Arc::clone(&next),
        );
        tasks.push(tokio::spawn(async move {
            let mut latencies = Vec::new();
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= records {
                    break;
                }
                let Some(instance) = ids.get(i % ids.len().max(1)).copied() else {
                    break;
                };
                latencies.push(append(&store, instance, &record).await?);
            }
            Ok::<_, BenchError>(latencies)
        }));
    }
    let mut all = Vec::with_capacity(records);
    for task in tasks {
        all.extend(task.await??);
    }
    let elapsed = started.elapsed();
    let records_per_second = (u128::try_from(records)? * 1_000_000)
        .checked_div(elapsed.as_micros())
        .unwrap_or(0);
    let p99_micros = percentile(&mut all, 99);
    println!(
        "concurrent: {records} records over {} executions from {workers} workers: {records_per_second} records/s, p99 {p99_micros} us",
        ids.len()
    );
    Ok(Concurrent {
        executions: ids.len(),
        workers,
        records,
        records_per_second,
        p99_micros,
    })
}

/// Runs the benchmark and writes its results; returns whether append p99
/// stays within [`APPEND_GROWTH_LIMIT`].
///
/// # Errors
///
/// Returns [`BenchError`] when a step fails before its measure is taken.
pub(crate) async fn run(options_in: &Options) -> Result<bool, BenchError> {
    let lengths = &options_in.lengths;
    if options_in.samples == 0
        || lengths.first() != Some(&1)
        || lengths.windows(2).any(|w| w.first() >= w.get(1))
    {
        return Err(BenchError::Settings);
    }
    let postgres = postgres().await?;
    let owner_options = options(&postgres, &postgres.url())?;
    migrate(&owner_options).await?;
    let owner = Store::connect(&owner_options, 4).await?;
    let connections = u32::try_from(options_in.workers + 2)?;
    let store = login(&postgres, &owner, "ferrotask_application", connections).await?;
    let record = record();

    let long = instances(&owner, 1).await?;
    let instance = long.first().copied().ok_or(BenchError::Settings)?;
    let (append, appended) =
        windows(&store, instance, &record, lengths, options_in.samples).await?;

    let started = Instant::now();
    let head = history::verify(store.pool(), instance).await?;
    let millis = started.elapsed().as_millis();
    let reached = head.map(|h| h.seq);
    if reached != i64::try_from(appended).ok() {
        return Err(BenchError::Verified {
            got: reached,
            want: appended,
        });
    }
    println!("verify: {appended} records in {millis} ms");

    let ids: Arc<[Uuid]> = instances(&owner, options_in.executions).await?.into();
    let concurrent = concurrent(
        &store,
        ids,
        Arc::new(record),
        options_in.workers,
        options_in.concurrent_records,
    )
    .await?;

    let signer_key = anchor_key()?;
    let signer = login(&postgres, &owner, "ferrotask_signer", 2).await?;
    let retention = login(&postgres, &owner, "ferrotask_retention", 2).await?;
    let checkpoint = checkpoint(&owner, &signer, &signer_key).await?;
    let segment_delete = segment_delete(
        &Roles {
            owner: &owner,
            signer: &signer,
            retention: &retention,
        },
        &signer_key,
        options_in.segment_records,
    )
    .await?;

    let first = append.first().map_or(0, |w| w.p99_micros);
    let last = append.last().map_or(0, |w| w.p99_micros);
    let growth = if first == 0 {
        f64::INFINITY
    } else {
        f64::from(u32::try_from(last)?) / f64::from(u32::try_from(first)?)
    };
    let growth = (growth * 1000.0).round() / 1000.0;
    let results = Results {
        benchmark: "history",
        samples: options_in.samples,
        append,
        append_p99_growth: growth,
        append_p99_growth_limit: APPEND_GROWTH_LIMIT,
        concurrent,
        verify: Verify {
            records: appended,
            millis,
        },
        checkpoint,
        segment_delete,
    };
    crate::write::<BenchError>(&options_in.output.out, &results)?;
    let within = growth <= APPEND_GROWTH_LIMIT;
    if within {
        println!(
            "append p99 grows {growth}x from the shortest to the longest history: within {APPEND_GROWTH_LIMIT}x"
        );
    } else {
        eprintln!(
            "append p99 grows {growth}x from the shortest to the longest history: above {APPEND_GROWTH_LIMIT}x"
        );
    }
    Ok(within)
}
