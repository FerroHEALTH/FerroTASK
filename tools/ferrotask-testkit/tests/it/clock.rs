// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

use std::path::{Path, PathBuf};

use ferrotask_engine::clock::Clock;
use ferrotask_testkit::clock::{CaseClock, Corpus, DEFAULT_INSTANT};
use jiff::{Timestamp, Unit, ZonedDateTime};

/// The corpus test files, relative to this crate's manifest.
const GUIDELINES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/specs/gdl-guideline-models/guidelines"
);

/// A case whose guideline reads `$currentDateTime` and whose sidecar pins it.
const PINNED_CASE: &str = "Pittsburgh_knee_rules.v1";

/// A case with no sidecar.
const UNPINNED_CASE: &str = "4As_test.v1";

/// The environment variable that tells the child probe where to write.
const PROBE_OUT: &str = "FERROTASK_CLOCK_PROBE_OUT";

/// Returns the `current_datetime` value a corpus test file carries, when it
/// carries a non-empty one.
fn carried_instant(test_file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(test_file).unwrap();
    let value = text
        .lines()
        .find_map(|line| line.strip_prefix("current_datetime:"))?
        .trim()
        .trim_matches(['\'', '"']);
    (!value.is_empty()).then(|| value.to_owned())
}

/// Returns the paths of every file in `folder` whose name ends in `suffix`,
/// sorted.
fn files(folder: &Path, suffix: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().ends_with(suffix))
        .collect();
    found.sort();
    found
}

#[test]
fn every_sidecar_names_a_corpus_case_and_agrees_with_it() {
    let sidecars = files(&Corpus::GdlGuidelineModels.sidecar_folder(), ".toml");
    assert!(!sidecars.is_empty(), "the corpus has sidecars to check");
    for sidecar in sidecars {
        let case = sidecar.file_stem().unwrap().to_string_lossy().into_owned();
        let test_file = Path::new(GUIDELINES).join(format!("{case}.test.yml"));
        assert!(test_file.is_file(), "{case} names no corpus test file");
        let clock = CaseClock::for_case(Corpus::GdlGuidelineModels, &case).unwrap();
        if let Some(carried) = carried_instant(&test_file) {
            let carried: Timestamp = carried.parse().unwrap();
            assert_eq!(
                carried,
                clock.instant().timestamp(),
                "the sidecar of {case} pins the instant its test file carries"
            );
        }
    }
}

#[test]
fn every_case_whose_test_file_carries_an_instant_has_a_sidecar() {
    for test_file in files(Path::new(GUIDELINES), ".test.yml") {
        if carried_instant(&test_file).is_none() {
            continue;
        }
        let name = test_file.file_name().unwrap().to_string_lossy();
        let case = name.strip_suffix(".test.yml").unwrap();
        let sidecar = Corpus::GdlGuidelineModels
            .sidecar_folder()
            .join(format!("{case}.toml"));
        assert!(
            sidecar.is_file(),
            "{case} carries an instant and has no sidecar"
        );
    }
}

/// Returns the whole years from a birth instant to the case clock's now, as
/// a guideline that computes an age from `$currentDateTime` does.
fn age_at(clock: &dyn Clock) -> i64 {
    let now: ZonedDateTime = clock.now();
    let birth = "2012-04-04T17:59:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .to_zoned_datetime(now.time_zone().clone());
    birth.until((Unit::Year, &now)).unwrap().get_years().into()
}

/// Writes the two case clocks and the age the pinned case computes to the
/// file the parent names, or checks they resolve when run on its own.
#[test]
fn child_probe_writes_the_case_clocks() {
    let pinned = CaseClock::for_case(Corpus::GdlGuidelineModels, PINNED_CASE).unwrap();
    let unpinned = CaseClock::for_case(Corpus::GdlGuidelineModels, UNPINNED_CASE).unwrap();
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
        .args(["clock::child_probe_writes_the_case_clocks", "--exact"])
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
fn a_case_gives_the_same_result_on_different_days() {
    let scratch = tempfile::tempdir().unwrap();
    let east = probe_under("Pacific/Kiritimati", &scratch.path().join("east"));
    let west = probe_under("Etc/GMT+12", &scratch.path().join("west"));
    assert_eq!(east, west, "the host's day reaches no case clock");
    let lines: Vec<&str> = east.lines().collect();
    assert_eq!(
        vec![
            "2019-11-28T00:00:00+01:00[Etc/GMT-1]",
            "2020-01-01T00:00:00+00:00[UTC]",
            "7",
        ],
        lines,
        "the pinned case runs at its sidecar, the other at {DEFAULT_INSTANT}, and the corpus's age of 7 follows"
    );
}
