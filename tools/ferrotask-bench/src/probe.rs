// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The worklist access probe benchmark (#80): the cost of asking the
//! reference CDR whether a caller reads each EHR a worklist holds open tasks
//! of (`docs/architecture.md` sections 7.7 and 11.3), against the testkit's
//! seeded reference CDR, with synthetic EHRs only.
//!
//! At each size the run probes that many distinct EHRs through the
//! production adapter's `reads_ehr`, the one probe `query_worklist` makes
//! per EHR, one call after another and with calls in flight, and records
//! each call's latency and the time to probe them all.

use std::time::{Duration, Instant};

use ferrotask_cdr::adapter::{BuildError, Config, ItsRestCdr, client_tls};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_testkit::containers::{HarnessError, cdr};
use ferrotask_testkit::seed::{Plan, SeedError, Seeder};
use openehr_its::rest::client::{Credentials, RetryPolicy};
use serde::Serialize;
use tokio::task::JoinSet;

use crate::Output;

/// The probe benchmark's settings.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    #[command(flatten)]
    output: Output,
    /// The distinct EHRs probed at each step, ascending.
    #[arg(long, value_delimiter = ',', default_value = "10,100,1000")]
    sizes: Vec<usize>,
    /// The probes in flight for the concurrent measure.
    #[arg(long, default_value_t = 8)]
    in_flight: usize,
    /// The seeding calls in flight.
    #[arg(long, default_value_t = 16)]
    concurrency: usize,
}

/// A benchmark run that failed before it measured.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ProbeBenchError {
    /// The CDR did not start.
    #[error("the CDR did not start")]
    Harness(#[from] HarnessError),
    /// The seeded CDR refused a call.
    #[error("the CDR was not seeded")]
    Seed(#[from] SeedError),
    /// The CDR client did not build.
    #[error("the CDR client did not build")]
    Client(#[from] BuildError),
    /// The CDR's TLS did not build.
    #[error("the CDR's TLS did not build")]
    Tls(#[from] rustls::Error),
    /// The CDR URL did not read.
    #[error("the CDR URL did not read")]
    Url(#[from] url::ParseError),
    /// A probe failed.
    #[error("a probe failed")]
    Probe(#[from] CdrError),
    /// A probe answered that a seeded EHR is not read.
    #[error("a seeded EHR was answered unreadable")]
    Unread,
    /// A probe task stopped.
    #[error("a probe task stopped")]
    Join(#[from] tokio::task::JoinError),
    /// The results did not encode.
    #[error("the results did not encode")]
    Encode(#[from] serde_json::Error),
    /// The results file was not written.
    #[error("the results file was not written")]
    Io(#[from] std::io::Error),
    /// The sizes do not ascend, or a count is zero.
    #[error("the sizes must ascend from 1 and in_flight and concurrency be at least 1")]
    Settings,
}

/// The probes at one size, taken one way.
#[derive(Debug, Serialize)]
struct Probes {
    total_millis: u128,
    per_probe_p50_micros: u128,
    per_probe_p99_micros: u128,
    per_probe_max_micros: u128,
}

/// Both measures at one size.
#[derive(Debug, Serialize)]
struct Step {
    ehrs: usize,
    sequential: Probes,
    concurrent: Probes,
}

/// The results file.
#[derive(Debug, Serialize)]
struct Results {
    benchmark: &'static str,
    in_flight: usize,
    steps: Vec<Step>,
}

/// The `percent` percentile of `samples` in microseconds, nearest rank.
fn percentile(samples: &mut [Duration], percent: usize) -> u128 {
    samples.sort_unstable();
    let rank = (samples.len() * percent).div_ceil(100).max(1);
    samples.get(rank - 1).map_or(0, Duration::as_micros)
}

fn probes(total: Duration, samples: &mut [Duration]) -> Probes {
    Probes {
        total_millis: total.as_millis(),
        per_probe_p50_micros: percentile(samples, 50),
        per_probe_p99_micros: percentile(samples, 99),
        per_probe_max_micros: percentile(samples, 100),
    }
}

/// The adapter over the started CDR, its authentication off.
fn adapter(base_url: &str) -> Result<ItsRestCdr, ProbeBenchError> {
    let config = Config::new(client_tls(rustls::RootCertStore::empty())?)
        .with_timeout(Duration::from_secs(60))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let url = url::Url::parse(base_url)?;
    Ok(ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        Credentials::bearer("unchecked"),
    )?)
}

/// Probes one EHR and returns its latency.
async fn probe(cdr: &ItsRestCdr, ehr: &EhrId) -> Result<Duration, ProbeBenchError> {
    let started = Instant::now();
    if !cdr.reads_ehr(ehr).await? {
        return Err(ProbeBenchError::Unread);
    }
    Ok(started.elapsed())
}

/// Probes `ehrs` one after another.
async fn sequential(cdr: &ItsRestCdr, ehrs: &[EhrId]) -> Result<Probes, ProbeBenchError> {
    let started = Instant::now();
    let mut samples = Vec::with_capacity(ehrs.len());
    for ehr in ehrs {
        samples.push(probe(cdr, ehr).await?);
    }
    Ok(probes(started.elapsed(), &mut samples))
}

/// Probes `ehrs` with at most `in_flight` calls at once.
async fn concurrent(
    cdr: &ItsRestCdr,
    ehrs: &[EhrId],
    in_flight: usize,
) -> Result<Probes, ProbeBenchError> {
    let started = Instant::now();
    let mut samples = Vec::with_capacity(ehrs.len());
    let mut running = JoinSet::new();
    for ehr in ehrs {
        if running.len() >= in_flight
            && let Some(done) = running.join_next().await
        {
            samples.push(done??);
        }
        let (cdr, ehr) = (cdr.clone(), ehr.clone());
        running.spawn(async move { probe(&cdr, &ehr).await });
    }
    while let Some(done) = running.join_next().await {
        samples.push(done??);
    }
    Ok(probes(started.elapsed(), &mut samples))
}

/// Runs the benchmark and writes its results; true when it measured.
///
/// # Errors
///
/// Returns [`ProbeBenchError`] for a run that failed before it measured.
pub(crate) async fn run(options: &Options) -> Result<bool, ProbeBenchError> {
    let sizes = &options.sizes;
    if sizes.is_empty()
        || sizes.first() == Some(&0)
        || !sizes.windows(2).all(|pair| pair.first() < pair.get(1))
        || options.in_flight == 0
        || options.concurrency == 0
    {
        return Err(ProbeBenchError::Settings);
    }
    let largest = sizes.last().copied().unwrap_or_default();
    let cdr = cdr().await?;
    let seeder = Seeder::new(cdr.base_url())?;
    let made = seeder
        .seed(&Plan {
            ehrs: largest,
            compositions_per_ehr: 0,
            concurrency: options.concurrency,
        })
        .await?;
    let ehrs: Vec<EhrId> = made.ehrs.into_iter().map(|ehr| ehr.ehr_id).collect();
    let adapter = adapter(cdr.base_url())?;
    probe(&adapter, ehrs.first().ok_or(ProbeBenchError::Settings)?).await?;
    let mut steps = Vec::with_capacity(sizes.len());
    for &size in sizes {
        let some = ehrs.get(..size).ok_or(ProbeBenchError::Settings)?;
        let sequential = sequential(&adapter, some).await?;
        let concurrent = concurrent(&adapter, some, options.in_flight).await?;
        eprintln!(
            "probe: {size} EHRs, {} ms one by one, {} ms with {} in flight",
            sequential.total_millis, concurrent.total_millis, options.in_flight
        );
        steps.push(Step {
            ehrs: size,
            sequential,
            concurrent,
        });
    }
    let results = Results {
        benchmark: "worklist-probe",
        in_flight: options.in_flight,
        steps,
    };
    std::fs::write(&options.output.out, serde_json::to_vec_pretty(&results)?)?;
    Ok(true)
}
