// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The read the time predicate of CDS 3.0.0 draft master06 ("The time
//! predicate") saves (#898): a synthetic history of one subject with an
//! observation every 15 minutes for a year, about 35,000 anchors, written
//! as the ISO 8601 text a CDR compares, and for each window the rows the
//! compiled query returns before the predicate (every row of the archetype)
//! and after it (the rows its comparisons keep), beside the rows the window
//! itself keeps. The anchor is constrained to a full date, so the lower
//! literal is a date. It fails when the predicate removes a row the window
//! keeps. No specification governs the benchmark: FerroTASK's own design.

use std::path::Path;

use ferrotask_engine::retrieve::compile::literals;
use jiff::tz::{Offset, TimeZone};
use jiff::{SignedDuration, Timestamp, ZonedDateTime};

use crate::Output;

/// The instant every window is evaluated at.
const NOW: &str = "2026-12-13T12:00:00Z";

/// The minutes between two observations.
const EVERY_MINUTES: i64 = 15;

/// The observations in one day.
const PER_DAY: i64 = 96;

/// The windows measured, as hours before the instant.
const WINDOWS: [(&str, i64); 5] = [
    ("-PT6H", 6),
    ("-P1D", 24),
    ("-P7D", 7 * 24),
    ("-P30D", 30 * 24),
    ("-P90D", 90 * 24),
];

#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    #[command(flatten)]
    output: Output,
    /// The days of history before the instant.
    #[arg(long, default_value_t = 365)]
    days: i64,
}

/// The benchmark could not run.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RetrieveBenchError {
    /// An instant or a literal is out of range.
    #[error("an instant is out of range")]
    Time(#[from] jiff::Error),
    /// A literal is out of range.
    #[error("a literal is out of range")]
    Literal(#[from] ferrotask_engine::temporal::OutOfRange),
    /// The results could not be written.
    #[error("the results could not be written")]
    Write(#[from] std::io::Error),
    /// The results could not be encoded.
    #[error("the results could not be encoded")]
    Encode(#[from] serde_json::Error),
}

/// What one window reads.
#[derive(Debug, serde::Serialize)]
struct Read {
    window: &'static str,
    lower_literal: Option<String>,
    rows_before: usize,
    rows_after: usize,
    rows_kept: usize,
}

/// The results file.
#[derive(Debug, serde::Serialize)]
struct Results {
    anchors: usize,
    every_minutes: i64,
    windows: Vec<Read>,
}

pub(crate) fn run(options: &Options) -> Result<bool, RetrieveBenchError> {
    let zone = TimeZone::fixed(Offset::from_seconds(3_600)?);
    let now: ZonedDateTime = NOW.parse::<Timestamp>()?.to_zoned_datetime(zone.clone());
    let count = options.days * PER_DAY;
    let anchors: Vec<(ZonedDateTime, String)> = (0..count)
        .map(|index| {
            let at = now.checked_sub(SignedDuration::from_mins(index * EVERY_MINUTES))?;
            let text = at.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string();
            Ok((at, text))
        })
        .collect::<Result<_, jiff::Error>>()?;
    let mut windows = Vec::new();
    let mut sound = true;
    for (window, hours) in WINDOWS {
        let lower = now.checked_sub(SignedDuration::from_hours(hours))?;
        let (from, _) = literals(Some(&lower), None, true)?;
        let after = anchors
            .iter()
            .filter(|(_, text)| from.as_deref().is_none_or(|from| text.as_str() >= from))
            .count();
        let kept = anchors
            .iter()
            .filter(|(at, _)| *at >= lower && *at <= now)
            .count();
        sound &= anchors.iter().all(|(at, text)| {
            !(*at >= lower && *at <= now)
                || from.as_deref().is_none_or(|from| text.as_str() >= from)
        });
        println!(
            "window {window}: {} rows before, {after} after, {kept} kept",
            anchors.len()
        );
        windows.push(Read {
            window,
            lower_literal: from,
            rows_before: anchors.len(),
            rows_after: after,
            rows_kept: kept,
        });
    }
    write(
        &options.output.out,
        &Results {
            anchors: anchors.len(),
            every_minutes: EVERY_MINUTES,
            windows,
        },
    )?;
    if !sound {
        eprintln!("the time predicate removed a row the window keeps");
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
