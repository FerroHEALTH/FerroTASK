// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The change detection benchmark (#431): the reference CDR's change feed
//! and FerroTASK's AQL poller (`docs/architecture.md` section 9.3), measured
//! through `serve`'s own change lane against the testkit's seeded reference
//! CDR as it grows, with synthetic compositions only.
//!
//! At each size the run commits notes at a fixed rate while the lane reads
//! the feed, and records each commit's lag from the CDR's answer to the
//! commit until the lane applies its event. It then times the change query
//! `eu.ferrotask::changes_since` per poll, empty and over the page those
//! commits made. The trigger fan-out measures wait on the watch index
//! (#503) and the executions they run over on the execution records (#57);
//! the results name them as pending.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ferrohealth_openpgp_pq::key::Key;
use ferrohealth_secret::secret_url::SecretUrl;
use ferrotask_cdr::adapter::{BuildError, Config, ItsRestCdr, client_tls};
use ferrotask_cdr::feed::{ItsRestFeed, Reader};
use ferrotask_engine::cdr::{EhrId, VersionUid};
use ferrotask_engine::change::{ChangeEvent, FeedDomain};
use ferrotask_server::audit::Recording;
use ferrotask_server::audit::cdr::Recorder;
use ferrotask_server::change::{ChangeLane, PAGE, PAGES_PER_ROUND, RoundError};
use ferrotask_server::config::audit::AuditSection;
use ferrotask_server::config::keys::JournalKey;
use ferrotask_server::journal::Lane;
use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::feed::{ChangeSink, FeedError};
use ferrotask_store::seal::{LookupKey, LookupKeys};
use ferrotask_store::sink::Sink;
use ferrotask_store::sink::file::FileSink;
use ferrotask_store::store::{Store, StoreError, migrate};
use ferrotask_store::transport::{StoreOptions, TransportError};
use ferrotask_testkit::containers::{CDR_READER_ISSUER, Cdr, HarnessError, cdr, postgres};
use ferrotask_testkit::seed::{Plan, SeedError, Seeder};
use openehr_its::rest::client::{Credentials, RetryPolicy};
use serde::Serialize;
use sqlx::PgConnection;

use crate::Output;
use crate::history::login;

/// The reader the change feed is granted to.
const READER: &str = "ferrotask-bench";

/// How often the lane reads the feed while commits arrive.
const ROUND_INTERVAL: Duration = Duration::from_millis(50);

/// How long the run waits for the last commit's event before it fails.
const DRAIN_BUDGET: Duration = Duration::from_secs(120);

/// The change benchmark's settings.
#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    #[command(flatten)]
    output: Output,
    /// The seeded compositions at which the feed and the poller are
    /// measured, ascending.
    #[arg(long, value_delimiter = ',', default_value = "1000,10000,50000")]
    sizes: Vec<usize>,
    /// The EHRs the compositions spread over.
    #[arg(long, default_value_t = 100)]
    ehrs: usize,
    /// The commits a second while the feed is measured.
    #[arg(long, default_value_t = 100)]
    rate: u32,
    /// The commits measured at each size.
    #[arg(long, default_value_t = 500)]
    changes: usize,
    /// The empty polls timed at each size.
    #[arg(long, default_value_t = 50)]
    polls: usize,
    /// The seeding calls in flight.
    #[arg(long, default_value_t = 16)]
    concurrency: usize,
}

/// A benchmark run that failed before it measured.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ChangeBenchError {
    /// A container did not start, or the feed was not granted.
    #[error("a container did not start")]
    Harness(#[from] HarnessError),
    /// The access record lane's configuration was refused.
    #[error("the access record lane's configuration was refused")]
    AuditConfig(#[source] ferrotask_server::config::error::Error),
    /// The access record lane did not open.
    #[error("the access record lane did not open")]
    Audit(#[source] ferrotask_server::audit::OpenError),
    /// The seeded CDR refused a call.
    #[error("the CDR was not seeded")]
    Seed(#[from] SeedError),
    /// A store URL was refused.
    #[error("a store URL was refused")]
    Transport(#[from] TransportError),
    /// The store did not migrate or connect.
    #[error("the store did not migrate or connect")]
    Store(#[from] StoreError),
    /// A store login was not made.
    #[error("a store login was not made")]
    Login(#[from] crate::history::BenchError),
    /// The CDR client did not build.
    #[error("the CDR client did not build")]
    Client(#[from] BuildError),
    /// The CDR's TLS did not build.
    #[error("the CDR's TLS did not build")]
    Tls(#[from] rustls::Error),
    /// The CDR URL did not read.
    #[error("the CDR URL did not read")]
    Url(#[from] url::ParseError),
    /// A feed round or a poll failed.
    #[error("a feed round or a poll failed")]
    Round(#[from] RoundError),
    /// The feed reader name was refused.
    #[error("the feed reader name was refused")]
    Reader,
    /// A run key was not generated.
    #[error("a run key was not generated")]
    Generate(#[from] ferrohealth_openpgp_pq::error::Error),
    /// A run key did not unlock as the server reads it.
    #[error("a run key did not unlock")]
    Unlock(#[from] ferrotask_server::config::error::Error),
    /// The lookup key was refused.
    #[error("the lookup key was refused")]
    Lookup,
    /// The reader task failed.
    #[error("the reader task failed")]
    Join(#[from] tokio::task::JoinError),
    /// Not every commit's event arrived within [`DRAIN_BUDGET`].
    #[error("{missing} of {changes} commits never reached the lane")]
    Undelivered {
        /// The commits whose event never arrived.
        missing: usize,
        /// The commits made.
        changes: usize,
    },
    /// The results did not encode.
    #[error("the results did not encode")]
    Encode(#[from] serde_json::Error),
    /// The results file was not written.
    #[error("the results file was not written")]
    Io(#[from] std::io::Error),
    /// The sizes do not ascend, or a count is zero.
    #[error("the sizes must ascend and the ehrs, rate, changes and polls be at least 1")]
    Settings,
}

/// The feed at one size.
#[derive(Debug, Serialize)]
struct Feed {
    changes: usize,
    lag_p50_millis: u128,
    lag_p99_millis: u128,
    lag_max_millis: u128,
}

/// The poller at one size.
#[derive(Debug, Serialize)]
struct Poll {
    empty_samples: usize,
    empty_p50_millis: u128,
    empty_p99_millis: u128,
    page_rows: usize,
    page_millis: u128,
}

/// Both measures at one size.
#[derive(Debug, Serialize)]
struct Step {
    compositions: usize,
    feed: Feed,
    poll: Poll,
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
    ehrs: usize,
    rate_per_second: u32,
    steps: Vec<Step>,
    pending: Vec<Pending>,
}

/// The sink that records when the lane applied each feed event, by the
/// versioned object it changed.
#[derive(Debug, Clone, Default)]
struct Arrivals(Arc<Mutex<BTreeMap<String, Instant>>>);

impl Arrivals {
    fn take(&self) -> BTreeMap<String, Instant> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl ChangeSink for Arrivals {
    fn apply(
        &self,
        _tx: &mut PgConnection,
        event: &ChangeEvent,
    ) -> impl Future<Output = Result<(), FeedError>> + Send {
        if event.seq.is_some() {
            let now = Instant::now();
            let mut arrived = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            for vo_id in event
                .versions
                .iter()
                .filter_map(|version| version.vo_id.clone())
            {
                arrived.entry(vo_id).or_insert(now);
            }
        }
        std::future::ready(Ok(()))
    }
}

/// The versioned object a version uid names.
fn object(version: &VersionUid) -> String {
    version
        .as_str()
        .split_once("::")
        .map_or(version.as_str(), |(object, _)| object)
        .to_owned()
}

/// The `percent` percentile of `samples` in milliseconds, nearest rank.
fn percentile(samples: &mut [Duration], percent: usize) -> u128 {
    samples.sort_unstable();
    let rank = (samples.len() * percent).div_ceil(100).max(1);
    samples.get(rank - 1).map_or(0, Duration::as_millis)
}

/// The adapter over the started CDR, its authentication off.
fn adapter(cdr: &Cdr) -> Result<ItsRestCdr, ChangeBenchError> {
    let config = Config::new(client_tls(rustls::RootCertStore::empty())?)
        .with_timeout(Duration::from_secs(60))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let url = url::Url::parse(cdr.base_url())?;
    Ok(ItsRestCdr::new(
        &config,
        move || Some(url.clone()),
        Credentials::bearer("unchecked"),
    )?)
}

/// The lane `serve` runs, over a store of its own and `adapter`.
async fn lane(
    adapter: ItsRestCdr,
    arrivals: Arrivals,
    sink: &Path,
) -> Result<
    (
        ChangeLane<Arrivals>,
        ferrotask_testkit::containers::Postgres,
    ),
    ChangeBenchError,
> {
    let postgres = postgres().await?;
    let owner_options = StoreOptions::from_url("bench.store_url", &SecretUrl::new(postgres.url()))?
        .with_root_certificate(postgres.ca().as_bytes().to_vec());
    migrate(&owner_options).await?;
    let owner = Store::connect(&owner_options, 2).await?;
    let store = login(&postgres, &owner, "ferrotask_application", 4).await?;
    let signer = Arc::new(JournalKey::from_key(&Key::generate(&[
        "FerroTASK bench journal <journal@ferrotask.invalid>",
    ])?)?);
    let journal = Lane::new(store.clone(), Sink::File(FileSink::new(sink)), signer);
    let lookup = LookupKey::new("lookup-bench", &[0x6c; 32])
        .ok()
        .and_then(|key| LookupKeys::new(vec![key]).ok())
        .ok_or(ChangeBenchError::Lookup)?;
    let mut audit = AuditSection {
        spool_dir: Some(sink.with_file_name("audit-spool")),
        ..AuditSection::default()
    };
    audit.endpoint.url = SecretUrl::new("https://127.0.0.1:9/fhir");
    let resolved = audit.resolve().map_err(ChangeBenchError::AuditConfig)?;
    let recording = Recording::open(&resolved).map_err(ChangeBenchError::Audit)?;
    let recorder = Recorder::new(
        recording.log().clone(),
        ferrotask_server::audit::system("ferrotask-bench"),
        || None,
    );
    let lane = ChangeLane::with_cdr(
        store.clone(),
        SettingsCache::new(store),
        journal,
        adapter,
        Arc::new(lookup),
        arrivals,
        recorder,
    );
    Ok((lane, postgres))
}

/// Reads the feed until a round applies nothing.
async fn drain(lane: &ChangeLane<Arrivals>, source: &ItsRestFeed) -> Result<(), ChangeBenchError> {
    while lane.round(source, FeedDomain::Clinical).await?.applied > 0 {}
    Ok(())
}

/// Commits `changes` notes at `rate` a second while a reader task reads the
/// feed, and returns each commit's lag until the lane applied its event.
async fn feed(
    lane: Arc<ChangeLane<Arrivals>>,
    source: Arc<ItsRestFeed>,
    arrivals: &Arrivals,
    seeder: &Seeder,
    commits: (&[EhrId], usize),
    options: &Options,
) -> Result<Feed, ChangeBenchError> {
    let (ehrs, first) = commits;
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let reader = tokio::spawn({
        let lane = Arc::clone(&lane);
        let source = Arc::clone(&source);
        async move {
            let mut stopped = stopped;
            while !*stopped.borrow() {
                lane.round(source.as_ref(), FeedDomain::Clinical).await?;
                tokio::select! {
                    () = tokio::time::sleep(ROUND_INTERVAL) => {}
                    _ = stopped.changed() => {}
                }
            }
            Ok::<_, RoundError>(())
        }
    });
    let mut committed = BTreeMap::new();
    let mut ticker = tokio::time::interval(
        Duration::from_secs(1)
            .checked_div(options.rate)
            .unwrap_or_default(),
    );
    for index in 0..options.changes {
        ticker.tick().await;
        let ehr = ehrs
            .get(index % ehrs.len())
            .ok_or(ChangeBenchError::Settings)?;
        let version = seeder
            .commit(ehr, &ferrotask_testkit::seed::note(first + index))
            .await?;
        committed.insert(object(&version), Instant::now());
    }
    let deadline = Instant::now() + DRAIN_BUDGET;
    let mut arrived = BTreeMap::new();
    loop {
        arrived.extend(arrivals.take());
        let missing = committed
            .keys()
            .filter(|key| !arrived.contains_key(*key))
            .count();
        if missing == 0 {
            break;
        }
        if Instant::now() >= deadline {
            let _sent = stop.send(true);
            return Err(ChangeBenchError::Undelivered {
                missing,
                changes: options.changes,
            });
        }
        tokio::time::sleep(ROUND_INTERVAL).await;
    }
    let _sent = stop.send(true);
    reader.await??;
    let mut lags: Vec<Duration> = committed
        .iter()
        .filter_map(|(key, at)| {
            arrived
                .get(key)
                .map(|got| got.saturating_duration_since(*at))
        })
        .collect();
    let feed = Feed {
        changes: options.changes,
        lag_p50_millis: percentile(&mut lags, 50),
        lag_p99_millis: percentile(&mut lags, 99),
        lag_max_millis: lags.last().map_or(0, Duration::as_millis),
    };
    Ok(feed)
}

/// Times one poll over the commits made since the last poll, then
/// `samples` polls with nothing new.
async fn poll(lane: &ChangeLane<Arrivals>, samples: usize) -> Result<Poll, ChangeBenchError> {
    let started = Instant::now();
    let polled = lane.poll().await?;
    let page_millis = started.elapsed().as_millis();
    let mut empty = Vec::with_capacity(samples);
    for _ in 0..samples {
        let started = Instant::now();
        lane.poll().await?;
        empty.push(started.elapsed());
    }
    Ok(Poll {
        empty_samples: samples,
        empty_p50_millis: percentile(&mut empty, 50),
        empty_p99_millis: percentile(&mut empty, 99),
        page_rows: polled.applied,
        page_millis,
    })
}

/// The measures of #431 that wait on another issue.
fn pending() -> Vec<Pending> {
    vec![
        Pending {
            measure: "cdr_reads_per_change",
            issue: 503,
        },
        Pending {
            measure: "trigger_evaluations_per_change",
            issue: 503,
        },
        Pending {
            measure: "zero_reads_for_an_unwatched_archetype",
            issue: 503,
        },
        Pending {
            measure: "commit_to_proposal_latency",
            issue: 503,
        },
        Pending {
            measure: "executions_waiting_on_triggers",
            issue: 57,
        },
    ]
}

/// Runs the benchmark and writes its results.
///
/// # Errors
///
/// Returns [`ChangeBenchError`] when a container, a call or a measure fails.
pub(crate) async fn run(options: &Options) -> Result<bool, ChangeBenchError> {
    let sizes = &options.sizes;
    if sizes.is_empty()
        || sizes.windows(2).any(|w| w.first() >= w.get(1))
        || options.ehrs == 0
        || options.rate == 0
        || options.changes == 0
        || options.polls == 0
    {
        return Err(ChangeBenchError::Settings);
    }
    let cdr = cdr().await?;
    cdr.grant_change_feed_to(CDR_READER_ISSUER, READER, READER)
        .await?;
    let seeder = Seeder::new(cdr.base_url())?;
    let made = seeder
        .seed(&Plan {
            ehrs: options.ehrs,
            compositions_per_ehr: 0,
            concurrency: options.concurrency,
        })
        .await?;
    let ehrs: Vec<EhrId> = made.ehrs.into_iter().map(|ehr| ehr.ehr_id).collect();
    let adapter = adapter(&cdr)?;
    let arrivals = Arrivals::default();
    let sink = std::env::temp_dir().join(format!("ferrotask-bench-change-{}", std::process::id()));
    std::fs::create_dir_all(&sink)?;
    let (lane, _postgres) = lane(adapter.clone(), arrivals.clone(), &sink).await?;
    let lane = Arc::new(lane);
    let reader = Reader::new(READER).map_err(|_refused| ChangeBenchError::Reader)?;
    let source = Arc::new(ItsRestFeed::new(adapter, reader));
    let mut written = 0usize;
    let mut steps = Vec::with_capacity(sizes.len());
    for &size in sizes {
        let grow = size.saturating_sub(written);
        let started = Instant::now();
        seeder
            .grow(&ehrs, written, grow, options.concurrency)
            .await?;
        written += grow;
        println!(
            "seeded {written} compositions ({grow} more in {} ms)",
            started.elapsed().as_millis()
        );
        drain(&lane, source.as_ref()).await?;
        arrivals.take();
        // The poll position moves to the newest commit, so the timed page
        // reads the measured commits alone.
        let full = usize::try_from(PAGE)
            .unwrap_or(usize::MAX)
            .saturating_mul(PAGES_PER_ROUND);
        while lane.poll().await?.applied >= full {}
        let feed = feed(
            Arc::clone(&lane),
            Arc::clone(&source),
            &arrivals,
            &seeder,
            (&ehrs, written),
            options,
        )
        .await?;
        written += options.changes;
        println!(
            "feed at {size}: lag p50 {} ms, p99 {} ms, max {} ms",
            feed.lag_p50_millis, feed.lag_p99_millis, feed.lag_max_millis
        );
        let poll = poll(&lane, options.polls).await?;
        println!(
            "poll at {size}: page of {} rows in {} ms",
            poll.page_rows, poll.page_millis
        );
        steps.push(Step {
            compositions: size,
            feed,
            poll,
        });
    }
    let results = Results {
        benchmark: "change",
        ehrs: options.ehrs,
        rate_per_second: options.rate,
        steps,
        pending: pending(),
    };
    write(&options.output.out, &results)?;
    std::fs::remove_dir_all(&sink)?;
    Ok(true)
}

fn write(path: &Path, results: &Results) -> Result<(), ChangeBenchError> {
    let mut text = serde_json::to_string_pretty(results)?;
    text.push('\n');
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)?;
    Ok(())
}
