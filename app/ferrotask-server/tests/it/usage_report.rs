// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The installation report to `FerroPULSE`: the reports the server builds
//! through `ferrohealth-usage-report`, each validated against the vendored
//! envelope v2 schema, the sends to a mock collector, and the off switches.
//!
//! The contract is `FerroPULSE` `docs/report-v2.md` at the commit
//! `docs/VERSIONS.md` pins; no other specification governs the report.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use ferrohealth_health::lifecycle::Lifecycle;
use ferrohealth_health::registry::{Check, HealthIndicator, Outcome, Registry};
use ferrohealth_usage_report::reporter::{Off, Reporter, StartOutcome, prepare};
use ferrohealth_usage_report::section::{Deployment, Endpoint, UsageReportSection};
use ferrotask_server::config::{Config, Profile};
use ferrotask_server::usage_report::{Reported, identity, window};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The vendored schema tree, `scripts/vendor/ferropulse-schemas.sh`.
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ferropulse/schemas")
}

#[expect(
    clippy::disallowed_types,
    reason = "the vendored schema and its examples are JSON a test reads whole"
)]
fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn validator() -> jsonschema::Validator {
    jsonschema::validator_for(&read_json(&fixtures().join("report-envelope.v2.json"))).unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "a report is checked as the JSON the collector reads"
)]
fn assert_valid(report: &serde_json::Value) {
    let errors: Vec<String> = validator()
        .iter_errors(report)
        .map(|error| error.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}\n{report:#}");
}

/// An indicator that answers the same state every time.
#[derive(Debug)]
struct Fixed {
    name: &'static str,
    up: bool,
}

impl HealthIndicator for Fixed {
    fn name(&self) -> &'static str {
        self.name
    }

    fn check(&self) -> Check<'_> {
        let up = self.up;
        Box::pin(async move {
            if up {
                Outcome::up()
            } else {
                Outcome::down("the synthetic upstream is down")
            }
        })
    }
}

fn section(state: &Path, endpoint: Option<&str>) -> UsageReportSection {
    let mut section = UsageReportSection {
        enabled: true,
        state_dir: Some(state.to_path_buf()),
        deployment: Deployment::Compose,
        ..UsageReportSection::default()
    };
    if let Some(url) = endpoint {
        section.endpoint = Endpoint::new(url).unwrap();
    }
    section
}

fn reporter(
    section: &UsageReportSection,
    store_up: bool,
) -> (
    Reporter<Reported>,
    Arc<ferrohealth_usage_report::window::Window>,
) {
    let registry = Registry::default()
        .and(Arc::new(Fixed {
            name: "store",
            up: store_up,
        }))
        .and(Arc::new(Fixed {
            name: "settings",
            up: true,
        }));
    let window = Arc::new(window());
    let product = Reported::new(
        Profile::Production,
        registry,
        Lifecycle::default(),
        Arc::clone(&window),
    );
    let prepared = prepare(section, None).unwrap();
    let reporter = Reporter::new(
        section,
        identity(),
        prepared,
        Arc::new(product),
        Arc::clone(&window),
        Instant::now(),
    )
    .unwrap();
    (reporter, window)
}

#[test]
fn the_vendored_examples_hold_to_the_schema() {
    let validator = validator();
    for (validity, valid) in [("valid", true), ("invalid", false)] {
        let dir = fixtures()
            .join("examples/report-envelope.v2")
            .join(validity);
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            assert_eq!(
                valid,
                validator.is_valid(&read_json(&path)),
                "{}",
                path.display()
            );
        }
    }
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn the_start_report_names_ferrotask_and_holds_to_the_schema() {
    let state = tempfile::tempdir().unwrap();
    let (reporter, _window) = reporter(&section(state.path(), None), false);
    let report = serde_json::to_value(reporter.start_report().await).unwrap();
    assert_valid(&report);
    assert_eq!("ferrotask", report["product"], "the product");
    assert_eq!("start", report["event"], "the event");
    assert_eq!("non-commercial", report["licence"], "the BUSL grant");
    assert_eq!(
        serde_json::json!({"profile": "production", "store_ok": false, "settings_ok": true}),
        report["status"],
        "the closed status"
    );
}

#[tokio::test]
async fn the_daily_report_carries_the_route_groups_and_holds_to_the_schema() {
    let state = tempfile::tempdir().unwrap();
    let (reporter, window) = reporter(&section(state.path(), None), true);
    window.record(
        &Method::GET,
        Some("/health/readiness"),
        StatusCode::OK,
        Duration::from_millis(3),
    );
    window.record(
        &Method::GET,
        None,
        StatusCode::NOT_FOUND,
        Duration::from_millis(4),
    );
    window.record(
        &Method::POST,
        Some("/ferrotask/rest/openehr/v1/task_execution/{uid}"),
        StatusCode::INTERNAL_SERVER_ERROR,
        Duration::from_millis(40),
    );
    let report = serde_json::to_value(reporter.daily_report().await).unwrap();
    assert_valid(&report);
    let groups = report["metrics"]["window_24h"]["groups"]
        .as_object()
        .unwrap();
    assert_eq!(
        vec!["other"],
        groups.keys().map(String::as_str).collect::<Vec<_>>(),
        "probes are not counted"
    );
    let text = report.to_string();
    for absent in ["/ferrotask/rest/openehr/v1", "/health", "{uid}"] {
        assert!(!text.contains(absent), "no request path: {text}");
    }
}

#[tokio::test]
async fn the_reports_reach_a_collector() {
    let collector = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/report"))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&collector)
        .await;
    let state = tempfile::tempdir().unwrap();
    let endpoint = format!("{}/v1/report", collector.uri());
    let (reporter, _window) = reporter(&section(state.path(), Some(&endpoint)), true);
    assert_eq!(
        StartOutcome::Sent(StatusCode::NO_CONTENT),
        reporter.send_start().await.unwrap(),
        "start"
    );
    assert_eq!(
        StatusCode::NO_CONTENT,
        reporter.send_daily().await.unwrap(),
        "daily"
    );
    for request in collector.received_requests().await.unwrap() {
        assert_valid(&serde_json::from_slice(&request.body).unwrap());
    }
}

#[test]
fn the_switch_a_ci_run_and_a_missing_state_directory_stop_the_report() {
    let state = tempfile::tempdir().unwrap();
    let off = UsageReportSection {
        enabled: false,
        ..section(state.path(), None)
    };
    assert!(
        matches!(prepare(&off, None), Err(Off::Switch)),
        "the switch"
    );
    assert!(
        matches!(
            prepare(&section(state.path(), None), Some("CI")),
            Err(Off::Ci("CI"))
        ),
        "a CI run"
    );
    let no_state = UsageReportSection {
        state_dir: None,
        ..section(state.path(), None)
    };
    assert!(
        matches!(prepare(&no_state, None), Err(Off::NoStateDir)),
        "no state directory"
    );
    let config =
        Config::from_sources(Some("[usage_report]\nenabled = false\n"), &BTreeMap::new()).unwrap();
    assert!(!config.usage_report.enabled, "the bootstrap switch reads");
}
