// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[decision_record]` section: snapshots off by default and reported
//! when on, and the digest keys with their ids.

use std::collections::BTreeMap;
use std::time::Duration;

use ferrotask_engine::decision::Snapshots;
use ferrotask_server::config::Config;
use ferrotask_server::config::decision::DecisionRecordSettings;
use ferrotask_server::config::error::Error;
use ferrotask_server::indicator::{SNAPSHOT_NOTICE, SNAPSHOTS};

use crate::support::{file, free_address, get, serve_logged, terminate};

const KEY: &str = "test-key-0123456789abcdef0123456789";

fn section(text: &str, profile: &str) -> Result<DecisionRecordSettings, Error> {
    let config = Config::from_sources(
        Some(&format!("profile = \"{profile}\"\n{text}")),
        &BTreeMap::new(),
    )?;
    config.decision_record.resolve(config.profile)
}

#[test]
fn snapshots_are_off_and_no_key_is_needed_by_default() {
    let settings = section("", "development").unwrap();
    assert_eq!(Snapshots::Off, settings.snapshots, "off by default");
    assert!(settings.keys.is_none(), "no key configured");
}

#[test]
fn the_current_key_digests_and_a_retired_one_stays_to_verify() {
    let old = file(&format!("old-{KEY}"));
    let new = file(&format!("new-{KEY}"));
    let settings = section(
        &format!(
            "[decision_record]\ncurrent_key = \"d2\"\n[[decision_record.keys]]\nid = \"d1\"\nsecret_file = \"{}\"\n[[decision_record.keys]]\nid = \"d2\"\nsecret_file = \"{}\"\n",
            old.path().display(),
            new.path().display()
        ),
        "production",
    )
    .unwrap();
    let ring = settings.keys.unwrap();
    assert_eq!("d2", ring.digest(b"x").key_id(), "the current key digests");
    let rendered = format!("{ring:?}");
    assert!(
        !rendered.contains(KEY),
        "no key material renders: {rendered}"
    );
}

#[test]
fn a_misnamed_short_or_inline_key_is_refused_by_its_key() {
    let short = section(
        "[decision_record]\ncurrent_key = \"d1\"\n[[decision_record.keys]]\nid = \"d1\"\nsecret = \"short\"\n",
        "development",
    )
    .unwrap_err();
    assert!(
        matches!(&short, Error::Value { key, .. } if key == "decision_record.keys.0"),
        "{short:?}"
    );
    let missing = section(
        &format!("[decision_record]\ncurrent_key = \"d9\"\n[[decision_record.keys]]\nid = \"d1\"\nsecret = \"{KEY}\"\n"),
        "development",
    )
    .unwrap_err();
    assert!(
        matches!(&missing, Error::Value { key, .. } if key == "decision_record.current_key"),
        "{missing:?}"
    );
    let inline = section(
        &format!("[decision_record]\ncurrent_key = \"d1\"\n[[decision_record.keys]]\nid = \"d1\"\nsecret = \"{KEY}\"\n"),
        "production",
    )
    .unwrap_err();
    assert!(matches!(&inline, Error::InlineSecret { .. }), "{inline:?}");
    assert!(
        !inline.to_string().contains(KEY),
        "no value in the refusal: {inline}"
    );
}

#[test]
fn snapshots_turned_on_are_reported_at_start_and_in_the_health_document() {
    let address = free_address();
    // NOTE: FerroTASK #223, docs/architecture.md section 8.4; port 1 holds no PostgreSQL, which this test does not need.
    let config = file(&format!(
        "profile = \"development\"\n\
         [server]\nlisten = \"{address}\"\nshutdown_timeout = \"5s\"\n\
         [store]\nurl = \"postgres://app:pw@localhost:1/ferrotask?sslmode=verify-full\"\n\
         [decision_record]\nvalue_snapshots = true\n"
    ));
    let log = tempfile::NamedTempFile::new().unwrap();
    let server = serve_logged(config.path(), address, log.path());
    let readiness = get(address, "/health/readiness");
    let status = terminate(server, Duration::from_secs(10));
    assert!(status.success(), "a drained stop exits 0: {status:?}");
    assert!(
        readiness.contains(SNAPSHOTS),
        "the health document names it: {readiness}"
    );
    assert!(readiness.contains("degraded"), "as degraded: {readiness}");
    let logged = std::fs::read_to_string(log.path()).unwrap();
    assert!(
        logged.contains(SNAPSHOT_NOTICE),
        "the start log says so: {logged}"
    );
}

#[test]
fn snapshots_off_add_no_indicator() {
    let address = free_address();
    let config = file(&format!(
        "profile = \"development\"\n\
         [server]\nlisten = \"{address}\"\nshutdown_timeout = \"5s\"\n\
         [store]\nurl = \"postgres://app:pw@localhost:1/ferrotask?sslmode=verify-full\"\n"
    ));
    let log = tempfile::NamedTempFile::new().unwrap();
    let server = serve_logged(config.path(), address, log.path());
    let readiness = get(address, "/health/readiness");
    let status = terminate(server, Duration::from_secs(10));
    assert!(status.success(), "a drained stop exits 0: {status:?}");
    assert!(
        !readiness.contains(SNAPSHOTS),
        "nothing to report: {readiness}"
    );
}
