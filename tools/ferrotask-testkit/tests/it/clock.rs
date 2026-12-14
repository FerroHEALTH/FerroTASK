// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use std::path::Path;

use ferrotask_engine::clock::Clock;
use ferrotask_testkit::clock::{CaseClock, DEFAULT_INSTANT};
use jiff::{Timestamp, Unit, ZonedDateTime};

/// A sidecar that pins an instant in a zone east of UTC.
const PINNED: &str = "instant = \"2019-11-28T00:00:00+01:00\"\nzone = \"Etc/GMT-1\"\n";

/// The environment variable that tells the child probe where to write.
const PROBE_OUT: &str = "FERROTASK_CLOCK_PROBE_OUT";

/// Returns the whole years from a birth instant to the clock's now, as an
/// evaluation that computes an age from the injected clock does.
fn age_at(clock: &dyn Clock) -> i64 {
    let now: ZonedDateTime = clock.now();
    let birth = "2012-04-04T17:59:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .to_zoned_datetime(now.time_zone().clone());
    birth.until((Unit::Year, &now)).unwrap().get_years().into()
}

/// Writes the two clocks and the age the pinned one computes to the file the
/// parent names, or checks they resolve when run on its own.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the parent test names the probe's output file through the child process's environment"
)]
fn child_probe_writes_the_clocks() {
    let pinned = CaseClock::from_sidecar(PINNED).unwrap();
    let unpinned = CaseClock::fallback();
    let report = format!(
        "{}\n{}\n{}\n",
        pinned.instant(),
        unpinned.instant(),
        age_at(&pinned.engine_clock())
    );
    if let Some(out) = std::env::var_os(PROBE_OUT) {
        std::fs::write(out, report).unwrap();
    }
}

/// Runs the child probe in a fresh process whose host time zone is `zone`
/// and returns what it wrote.
fn probe_under(zone: &str, out: &Path) -> String {
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["clock::child_probe_writes_the_clocks", "--exact"])
        .env("TZ", zone)
        .env(PROBE_OUT, out)
        .status()
        .unwrap();
    assert!(status.success(), "the child probe under {zone} passes");
    std::fs::read_to_string(out).unwrap()
}

// NOTE: docs/architecture.md section 6.6 holds an evaluation to its injected instant;
// at every moment these two host zones (UTC+14 and UTC-12) are on different days.
#[test]
fn a_clock_gives_the_same_result_on_different_days() {
    let scratch = tempfile::tempdir().unwrap();
    let east = probe_under("Pacific/Kiritimati", &scratch.path().join("east"));
    let west = probe_under("Etc/GMT+12", &scratch.path().join("west"));
    assert_eq!(east, west, "the host's day reaches no test clock");
    let lines: Vec<&str> = east.lines().collect();
    assert_eq!(
        vec![
            "2019-11-28T00:00:00+01:00[Etc/GMT-1]",
            "2020-01-01T00:00:00+00:00[UTC]",
            "7",
        ],
        lines,
        "the pinned clock runs at its sidecar, the other at {DEFAULT_INSTANT}, and the age of 7 follows"
    );
}
