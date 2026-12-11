// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR's location comes from the `cdr` runtime setting, and the CDR
//! indicator reports a deployment that names none.

use ferrohealth_health::registry::Outcome;
use ferrotask_server::cdr::base_url;
use ferrotask_server::indicator::{CDR_UNKNOWN, CDR_UNSET, cdr_outcome};
use ferrotask_server::settings::schema::Groups;
use ferrotask_server::settings::snapshot::Snapshot;

fn snapshot(url: Option<&str>) -> Snapshot {
    let mut groups = Groups::default();
    groups.cdr.base_url = url.map(str::to_owned);
    Snapshot::new(1, groups)
}

#[test]
fn the_base_url_is_the_cdr_setting_and_none_on_a_fresh_deployment() {
    assert_eq!(
        None,
        base_url(&snapshot(None)),
        "a fresh deployment names none"
    );
    let set = snapshot(Some("https://cdr.test/openehr/v1"));
    assert_eq!(
        Some("https://cdr.test/openehr/v1"),
        base_url(&set).as_ref().map(url::Url::as_str)
    );
}

#[test]
fn an_unset_cdr_is_reported_degraded_and_a_set_one_up() {
    assert_eq!(
        Outcome::degraded(CDR_UNSET),
        cdr_outcome(Some(&snapshot(None)))
    );
    assert_eq!(
        Outcome::up(),
        cdr_outcome(Some(&snapshot(Some("https://cdr.test/openehr/v1"))))
    );
    assert_eq!(Outcome::degraded(CDR_UNKNOWN), cdr_outcome(None));
}

#[test]
fn the_scope_ceiling_is_the_cdr_setting_and_none_while_empty() {
    use ferrotask_server::cdr::scope_ceiling;

    assert_eq!(None, scope_ceiling(&snapshot(None)), "nothing is asked for");
    let mut groups = Groups::default();
    groups.cdr.scope_ceiling = vec!["user/composition-*.r".to_owned(), "user/aql-*.s".to_owned()];
    let ceiling = scope_ceiling(&Snapshot::new(2, groups)).unwrap();
    assert!(ceiling.contains("user/composition-*.r"));
    assert!(ceiling.contains("user/aql-*.s"));
}

#[test]
fn a_failed_round_backs_off_doubling_within_its_bound_and_jitter() {
    use std::time::Duration;

    use ferrotask_server::change::{MAX_BACKOFF, backoff};

    let minute = Duration::from_secs(60);
    assert_eq!(
        minute,
        backoff(minute, 0, u64::MAX),
        "no failure, no wait added"
    );
    let once = backoff(minute, 1, 0);
    assert_eq!(Duration::from_secs(120), once);
    let jittered = backoff(minute, 1, 5_000);
    assert_eq!(Duration::from_secs(125), jittered, "a tenth at most");
    assert!(backoff(minute, 1, u64::MAX) < Duration::from_secs(132));
    assert_eq!(MAX_BACKOFF, backoff(minute, 40, 0), "bounded");
    let slow = Duration::from_secs(7200);
    assert_eq!(slow, backoff(slow, 3, 0), "never below the interval");
}

#[test]
fn an_assurance_refusal_degrades_the_health_document_with_its_status_and_request_id() {
    use ferrotask_server::change::Refused;
    use ferrotask_server::indicator::assurance_outcome;

    assert_eq!(Outcome::up(), assurance_outcome(None));
    let degraded = assurance_outcome(Some(&Refused {
        status: http::StatusCode::UNAUTHORIZED,
        request_id: "req-7".to_owned(),
    }));
    let text = format!("{degraded:?}");
    assert!(text.contains("cdr_assurance_refused"), "{text}");
    assert!(text.contains("401") && text.contains("req-7"), "{text}");
}

#[tokio::test]
async fn the_replay_reads_a_served_template_a_missing_one_and_a_failure_apart() {
    use std::time::Duration;

    use ferrotask_cdr::adapter::{Config, ItsRestCdr, client_tls};
    use ferrotask_server::cdr::Served;
    use ferrotask_store::upload::{ServedTemplates, TemplateFormat};
    use openehr_its::rest::client::{Credentials, RetryPolicy};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    for (id, status) in [("served.v1", 200), ("gone.v1", 404), ("down.v1", 503)] {
        Mock::given(method("GET"))
            .and(path(format!("/openehr/v1/definition/template/adl1.4/{id}")))
            .respond_with(
                ResponseTemplate::new(status)
                    .insert_header("content-type", "application/xml")
                    .set_body_string("<template/>"),
            )
            .mount(&server)
            .await;
    }
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(5))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let url = url::Url::parse(&format!("{}/openehr/v1", server.uri())).unwrap();
    let cdr =
        ItsRestCdr::new(&config, move || Some(url.clone()), Credentials::bearer("t")).unwrap();
    let templates = Served(&cdr);
    assert_eq!(
        Some(b"<template/>".to_vec()),
        templates
            .served("served.v1", TemplateFormat::Adl14)
            .await
            .unwrap()
    );
    assert_eq!(
        None,
        templates
            .served("gone.v1", TemplateFormat::Adl14)
            .await
            .unwrap(),
        "a template the CDR serves no more"
    );
    assert!(
        templates
            .served("down.v1", TemplateFormat::Adl14)
            .await
            .is_err(),
        "a failure is no answer"
    );
}
