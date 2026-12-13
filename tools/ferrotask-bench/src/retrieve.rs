// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The read the time predicate of CDS 3.0.0 draft master06 ("The time
//! predicate") saves (#898, #935), against the testkit's reference CDR. One
//! subject holds a reading every 15 minutes for a year, about 35,000
//! compositions, under a template that constrains each reading's time to a
//! complete date. Each window's data requirement is compiled and registered
//! as its stored query; the run times the read and counts the rows of the
//! query with no window (every row of the archetype, the read before the
//! predicate) and of each window's query (the read after it), beside the
//! rows the window itself keeps. It fails when a window's query returns
//! fewer rows than the window keeps. No specification governs the
//! benchmark: FerroTASK's own design.

use std::path::Path;
use std::time::{Duration, Instant};

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_engine::cdr::{CdrPort, EhrId, QueryRequest};
use ferrotask_engine::retrieve::compile::{CompiledRequirement, Reader};
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_testkit::containers::cdr;
use ferrotask_testkit::seed::{
    READING_ARCHETYPE, READING_TEMPLATE, READING_TIME_PATH, Seeder, reading, subject,
};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use openehr_cds::draft::cds_3_0::data::data_requirement::DataRequirement;
use openehr_rm::Generation;
use serde::Serialize;

use crate::Output;
use crate::change::{ChangeBenchError, adapter};

/// The instant every window is evaluated at, the newest reading's time.
const NOW: &str = "2026-12-13T12:00:00Z";

/// The minutes between two readings.
const EVERY_MINUTES: i64 = 15;

/// The readings in one day.
const PER_DAY: i64 = 96;

/// The windows measured, as their start offset and its length in hours.
const WINDOWS: [(&str, i64); 5] = [
    ("-PT6H", 6),
    ("-P1D", 24),
    ("-P7D", 7 * 24),
    ("-P30D", 30 * 24),
    ("-P90D", 90 * 24),
];

/// The artefact the requirements' stored queries are registered under.
const ARTEFACT: [u8; 32] = [0x9b; 32];

#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    #[command(flatten)]
    output: Output,
    /// The days of readings before the instant.
    #[arg(long, default_value_t = 365)]
    days: i64,
    /// The reads timed per query.
    #[arg(long, default_value_t = 5)]
    samples: usize,
    /// The commits in flight while seeding.
    #[arg(long, default_value_t = 16)]
    concurrency: usize,
}

/// The benchmark could not run.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RetrieveBenchError {
    /// The reference CDR or its adapter did not start.
    #[error(transparent)]
    Cdr(#[from] ChangeBenchError),
    /// The harness did not start the CDR.
    #[error(transparent)]
    Harness(#[from] ferrotask_testkit::containers::HarnessError),
    /// The CDR was not seeded.
    #[error(transparent)]
    Seed(#[from] ferrotask_testkit::seed::SeedError),
    /// A seeding task did not finish.
    #[error("a seeding task did not finish")]
    Join(#[from] tokio::task::JoinError),
    /// The reading template does not read.
    #[error("the reading template does not read")]
    Template(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A data requirement does not read or compile.
    #[error("a data requirement does not compile")]
    Requirement(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The CDR refused to register or run a stored query.
    #[error("the CDR refused a stored query")]
    Query(#[source] ferrotask_cdr::error::CdrError),
    /// An instant is out of range.
    #[error("an instant is out of range")]
    Time(#[from] jiff::Error),
    /// A window bound is out of range.
    #[error("a window bound is out of range")]
    Bound(#[from] ferrotask_engine::temporal::OutOfRange),
    /// The results could not be written.
    #[error("the results could not be written")]
    Write(#[from] std::io::Error),
    /// The results could not be encoded.
    #[error("the results could not be encoded")]
    Encode(#[from] serde_json::Error),
}

/// One query's read.
#[derive(Debug, Serialize)]
struct Read {
    rows: usize,
    p50_millis: u128,
    max_millis: u128,
}

/// What one window's query reads, with the predicate.
#[derive(Debug, Serialize)]
struct Window {
    start_offset: &'static str,
    rows_kept: usize,
    after: Read,
}

/// The results file.
#[derive(Debug, Serialize)]
struct Results {
    benchmark: &'static str,
    readings: usize,
    every_minutes: i64,
    before: Read,
    windows: Vec<Window>,
}

/// The JSON of a requirement on the readings' time, with `window` when one
/// is given.
fn requirement(window: Option<&str>) -> Result<DataRequirement, RetrieveBenchError> {
    let window = window.map_or_else(String::new, |start| {
        format!(
            r#", "window": {{"_type": "TIME_WINDOW", "anchor_path": "{READING_TIME_PATH}",
               "start_offset": {{"_type": "Iso8601_duration", "value": "{start}"}}}}"#
        )
    });
    let json = format!(
        r#"{{"_type": "DATA_REQUIREMENT", "name": "readings",
            "archetype_id": "{READING_ARCHETYPE}",
            "elements": [{{"_type": "ELEMENT_BINDING", "name": "taken",
              "path": "{READING_TIME_PATH}", "rm_type": "DV_DATE_TIME"}}],
            "cardinality": "many"{window}}}"#
    );
    serde_json::from_str(&json).map_err(|error| RetrieveBenchError::Requirement(Box::new(error)))
}

/// Compiles `requirement` at the JSON pointer `path` and registers its
/// stored query.
async fn registered(
    port: &ItsRestCdr,
    templates: &Templates,
    (requirement, path): (&DataRequirement, &str),
) -> Result<CompiledRequirement, RetrieveBenchError> {
    let compiled = CompiledRequirement::compile(
        requirement,
        Reader::Retrieve,
        Generation::V1_2,
        templates,
        path,
    )
    .map_err(|error| RetrieveBenchError::Requirement(Box::new(error)))?;
    port.register_query(&compiled.stored_query(&ARTEFACT))
        .await
        .map_err(RetrieveBenchError::Query)?;
    Ok(compiled)
}

/// Runs `request` `samples` times and returns its rows and timings.
async fn timed(
    port: &ItsRestCdr,
    request: &QueryRequest,
    samples: usize,
) -> Result<Read, RetrieveBenchError> {
    let mut times: Vec<Duration> = Vec::with_capacity(samples);
    let mut rows = 0;
    for _ in 0..samples.max(1) {
        let started = Instant::now();
        let read = port
            .query(request)
            .await
            .map_err(RetrieveBenchError::Query)?;
        times.push(started.elapsed());
        rows = read.rows.len();
    }
    times.sort_unstable();
    let p50 = times
        .get(times.len().div_euclid(2))
        .copied()
        .unwrap_or_default();
    let max = times.last().copied().unwrap_or_default();
    Ok(Read {
        rows,
        p50_millis: p50.as_millis(),
        max_millis: max.as_millis(),
    })
}

/// Commits one reading per instant of `times` to `ehr`, `concurrency` at a
/// time.
async fn seed(
    seeder: &Seeder,
    ehr: &EhrId,
    times: &[Timestamp],
    concurrency: usize,
) -> Result<(), RetrieveBenchError> {
    for chunk in times.chunks(concurrency.max(1)) {
        let mut tasks = tokio::task::JoinSet::new();
        for at in chunk {
            let (seeder, ehr, composition) = (seeder.clone(), ehr.clone(), reading(*at));
            tasks.spawn(async move { seeder.commit(&ehr, &composition).await });
        }
        while let Some(done) = tasks.join_next().await {
            done??;
        }
    }
    Ok(())
}

pub(crate) async fn run(options: &Options) -> Result<bool, RetrieveBenchError> {
    let now: ZonedDateTime = NOW.parse::<Timestamp>()?.to_zoned_datetime(TimeZone::UTC);
    let times: Vec<Timestamp> = (0..options.days * PER_DAY)
        .map(|index| {
            now.timestamp()
                .checked_sub(SignedDuration::from_mins(index * EVERY_MINUTES))
        })
        .collect::<Result<_, _>>()?;
    let cdr = cdr().await?;
    let seeder = Seeder::new(cdr.base_url())?;
    seeder.upload(READING_TEMPLATE).await?;
    let ehr = seeder.create_ehr(&subject(0)).await?;
    let started = Instant::now();
    seed(&seeder, &ehr, &times, options.concurrency).await?;
    println!(
        "seeded {} readings in {} ms",
        times.len(),
        started.elapsed().as_millis()
    );
    let port = adapter(&cdr)?;
    let template = openehr_its::opt14::from_xml(READING_TEMPLATE)
        .map_err(|error| RetrieveBenchError::Template(Box::new(error)))?;
    let templates = Templates::new([template])
        .map_err(|error| RetrieveBenchError::Template(Box::new(error)))?;
    let every = registered(
        &port,
        &templates,
        (&requirement(None)?, "/data_requirements/0"),
    )
    .await?;
    let before = timed(
        &port,
        &every.request(&ARTEFACT, &ehr, &now)?,
        options.samples,
    )
    .await?;
    let mut windows = Vec::new();
    let mut sound = true;
    for (index, (window, hours)) in (1_usize..).zip(WINDOWS) {
        let path = format!("/data_requirements/{index}");
        let compiled = registered(&port, &templates, (&requirement(Some(window))?, &path)).await?;
        let lower = now
            .timestamp()
            .checked_sub(SignedDuration::from_hours(hours))?;
        let kept = times.iter().filter(|at| **at >= lower).count();
        let after = timed(
            &port,
            &compiled.request(&ARTEFACT, &ehr, &now)?,
            options.samples,
        )
        .await?;
        sound &= after.rows >= kept;
        println!(
            "window {window}: {} rows in {} ms before, {} rows in {} ms after, {kept} kept",
            before.rows, before.p50_millis, after.rows, after.p50_millis
        );
        windows.push(Window {
            start_offset: window,
            rows_kept: kept,
            after,
        });
    }
    write(
        &options.output.out,
        &Results {
            benchmark: "retrieve",
            readings: times.len(),
            every_minutes: EVERY_MINUTES,
            before,
            windows,
        },
    )?;
    if !sound {
        eprintln!("a window's query returned fewer rows than the window keeps");
    }
    Ok(sound)
}

fn write(path: &Path, results: &Results) -> Result<(), RetrieveBenchError> {
    let mut text = serde_json::to_string_pretty(results)?;
    text.push('\n');
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)?;
    Ok(())
}
