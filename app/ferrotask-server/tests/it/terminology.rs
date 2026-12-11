// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The terminology adapter over `ferrobridge-term` as the CDS 3.0.0
//! evaluation's `TerminologyServer` (draft master07), against a `wiremock`
//! FHIR R4 terminology server: the versions sent, each function's reading,
//! the "Not a member" rule and every failure typed, never `False`.

use std::time::Duration;

use axum::http::StatusCode;
use ferrobridge_term::client::Client;
use ferrobridge_term::config::{Config as ClientConfig, RetryPolicy, WireVersion};
use ferrotask_server::terminology::ServerTerminology;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SCT: &str = "http://snomed.info/sct";
const FHIR_JSON: &str = "application/fhir+json";

/// The adapter over a client for `server`, sending each request once.
fn adapter(server: &MockServer) -> ServerTerminology {
    let base = url::Url::parse(&format!("{}/fhir", server.uri())).unwrap();
    let config = ClientConfig::new(base, WireVersion::R4)
        .with_timeout(Duration::from_secs(5))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    ServerTerminology::new(Client::new(config).unwrap())
}

fn json(status: u16, body: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_raw(body.to_owned(), FHIR_JSON)
}

fn parameters(name: &str, value: &str) -> String {
    format!(r#"{{"resourceType":"Parameters","parameter":[{{"name":"{name}",{value}}}]}}"#)
}

fn outcome(code: &str, tx: Option<&str>) -> String {
    let details = tx.map_or(String::new(), |tx| {
        format!(
            r#","details":{{"coding":[{{"system":"http://hl7.org/fhir/tools/CodeSystem/tx-issue-type","code":"{tx}"}}]}}"#
        )
    });
    format!(
        r#"{{"resourceType":"OperationOutcome","issue":[{{"severity":"error","code":"{code}"{details}}}]}}"#
    )
}

async fn mount(server: &MockServer, operation: &str, response: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path(format!("/fhir/{operation}")))
        .respond_with(response)
        .mount(server)
        .await;
}

use ferrotask_cds::evaluate::terminology::{
    Coding, Function, Question, TerminologyServer, ValueSet,
};
use ferrotask_server::terminology::{AskError, TerminologyError};

fn coding(code: &str) -> Coding {
    Coding {
        reference: "sct".to_owned(),
        system: SCT.to_owned(),
        version: Some("http://snomed.info/sct/900000000000207008/version/20260101".to_owned()),
        code: code.to_owned(),
    }
}

fn membership() -> Question {
    Question {
        function: Function::InValueSet,
        code_a: coding("49436004"),
        code_b: None,
        value_set: Some(ValueSet {
            name: "af".to_owned(),
            url: "http://example.org/fhir/ValueSet/af".to_owned(),
            version: Some("2.1.0".to_owned()),
        }),
    }
}

fn subsumption() -> Question {
    Question {
        function: Function::Subsumes,
        code_a: coding("372862008"),
        code_b: Some(coding("372756006")),
        value_set: None,
    }
}

#[tokio::test]
async fn a_refused_subsumes_is_a_typed_failure_with_status_and_body() {
    let server = MockServer::start().await;
    let body = outcome("not-found", Some("unknown"));
    mount(&server, "CodeSystem/$subsumes", json(422, &body)).await;
    let error = adapter(&server).ask(&subsumption()).await.unwrap_err();
    assert_eq!(
        Some(StatusCode::UNPROCESSABLE_ENTITY),
        error.source.status(),
        "the status"
    );
    let upstream = error.source.upstream().unwrap();
    assert_eq!(body, upstream.body(), "the body as received");
    assert!(
        upstream.outcome().is_some(),
        "the OperationOutcome is decoded"
    );
    assert!(
        !error.to_string().contains("not-found"),
        "the display names no body: {error}"
    );
}

#[tokio::test]
async fn an_unsupported_value_set_is_a_typed_failure() {
    let server = MockServer::start().await;
    mount(
        &server,
        "ValueSet/$validate-code",
        json(404, &outcome("not-found", Some("not-found"))),
    )
    .await;
    let error = adapter(&server).ask(&membership()).await.unwrap_err();
    assert_eq!(
        Some(StatusCode::NOT_FOUND),
        error.source.status(),
        "never not-a-member"
    );
}

/// A `result` `false` answer carrying `extra` parameters after `result`.
fn not_valid(extra: &str) -> String {
    format!(
        r#"{{"resourceType":"Parameters","parameter":[{{"name":"result","valueBoolean":false}}{extra}]}}"#
    )
}

/// An `issues` parameter with one issue of `severity` and `code`, with a
/// `tx-issue-type` coding when `tx` names one.
fn issues(severity: &str, code: &str, tx: Option<&str>) -> String {
    let resource = outcome(code, tx).replacen(
        r#""severity":"error""#,
        &format!(r#""severity":"{severity}""#),
        1,
    );
    format!(r#",{{"name":"issues","resource":{resource}}}"#)
}

async fn validate(body: &str) -> Result<bool, AskError> {
    let server = MockServer::start().await;
    mount(&server, "ValueSet/$validate-code", json(200, body)).await;
    adapter(&server)
        .ask(&membership())
        .await
        .map(|answer| answer.holds)
}

// NOTE: CDS 3.0.0 draft master07, "Not a member": `result` false with no issue, or
// with issues naming only the code's membership, is `False`.
#[tokio::test]
async fn a_false_result_with_no_issue_is_not_a_member() {
    assert!(!validate(&not_valid("")).await.unwrap());
}

#[tokio::test]
async fn a_false_result_whose_errors_name_only_membership_is_not_a_member() {
    for tx in ["not-in-vs", "invalid-code", "code-rule"] {
        let member = validate(&not_valid(&issues("error", "code-invalid", Some(tx))))
            .await
            .unwrap();
        assert!(!member, "{tx} reports the code outside the value set");
    }
    let warned = validate(&not_valid(&issues("warning", "business-rule", None)))
        .await
        .unwrap();
    assert!(!warned, "a warning does not stop the check");
}

// NOTE: CDS 3.0.0 draft master07, "Failure": any other `false` answer is a failure,
// never read as `False`.
#[tokio::test]
async fn a_false_result_with_an_error_issue_is_a_typed_failure() {
    let cases = [
        ("error", "not-found", Some("not-found")),
        ("error", "invalid", Some("vs-invalid")),
        ("error", "not-found", Some("cannot-infer")),
        ("error", "not-supported", None),
        ("fatal", "exception", None),
        ("fatal", "code-invalid", Some("not-in-vs")),
    ];
    for (severity, code, tx) in cases {
        let error = validate(&not_valid(&issues(severity, code, tx)))
            .await
            .unwrap_err();
        let outcome = error
            .source
            .unchecked_outcome()
            .unwrap_or_else(|| panic!("{severity} {code} {tx:?} carries its outcome"));
        assert_eq!(1, outcome.issues.len());
        assert_eq!(severity, outcome.issues[0].severity);
    }
}

#[tokio::test]
async fn a_false_result_caused_by_an_unknown_system_is_a_typed_failure() {
    let error = validate(&not_valid(
        r#",{"name":"x-caused-by-unknown-system","valueCanonical":"http://example.org/unknown"}"#,
    ))
    .await
    .unwrap_err();
    assert!(
        matches!(error.source, TerminologyError::Unchecked { .. }),
        "never not-a-member"
    );
}

mod cds {
    //! The same adapter as the CDS 3.0.0 evaluation's terminology server
    //! (draft master07, "The terminology functions").

    use ferrotask_cds::evaluate::terminology::{
        Coding, Function, Question, TerminologyServer, ValueSet,
    };
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer};

    use super::{SCT, adapter, json, mount, outcome, parameters};

    fn coding(code: &str) -> Coding {
        Coding {
            reference: "sct".to_owned(),
            system: SCT.to_owned(),
            version: Some("http://snomed.info/sct/900000000000207008/version/20260101".to_owned()),
            code: code.to_owned(),
        }
    }

    fn pair(function: Function) -> Question {
        Question {
            function,
            code_a: coding("372862008"),
            code_b: Some(coding("372756006")),
            value_set: None,
        }
    }

    fn membership() -> Question {
        Question {
            function: Function::InValueSet,
            code_a: coding("49436004"),
            code_b: None,
            value_set: Some(ValueSet {
                name: "af".to_owned(),
                url: "http://example.org/fhir/ValueSet/af".to_owned(),
                version: Some("2.1.0".to_owned()),
            }),
        }
    }

    // NOTE: CDS 3.0.0 draft master07: `in_value_set` sends the value set's URL and
    // version, `system`, `systemVersion` and `code`.
    #[tokio::test]
    async fn in_value_set_sends_both_versions_and_reads_the_result() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/fhir/ValueSet/$validate-code"))
            .and(body_string_contains("valueSetVersion"))
            .and(body_string_contains("2.1.0"))
            .and(body_string_contains("systemVersion"))
            .and(body_string_contains("version/20260101"))
            .and(body_string_contains("49436004"))
            .respond_with(json(200, &parameters("result", r#""valueBoolean":true"#)))
            .expect(1)
            .mount(&server)
            .await;
        let answer = adapter(&server).ask(&membership()).await.unwrap();
        assert!(answer.holds);
        assert_eq!(
            "2.1.0", answer.version,
            "the pinned value set version answered"
        );
    }

    #[tokio::test]
    async fn a_false_membership_with_only_membership_issues_is_not_a_member() {
        let server = MockServer::start().await;
        let body = format!(
            r#"{{"resourceType":"Parameters","parameter":[{{"name":"result","valueBoolean":false}},{{"name":"issues","resource":{}}}]}}"#,
            outcome("code-invalid", Some("not-in-vs"))
        );
        mount(&server, "ValueSet/$validate-code", json(200, &body)).await;
        assert!(!adapter(&server).ask(&membership()).await.unwrap().holds);
    }

    // NOTE: CDS 3.0.0 draft master07, Failure: a failure is never read as `False`, and
    // the result records the server's status.
    #[tokio::test]
    async fn a_failed_membership_is_an_error_naming_the_status() {
        let server = MockServer::start().await;
        mount(
            &server,
            "ValueSet/$validate-code",
            json(503, &outcome("transient", None)),
        )
        .await;
        let error = adapter(&server).ask(&membership()).await.unwrap_err();
        assert!(error.to_string().contains("status 503"), "{error}");
    }

    // NOTE: CDS 3.0.0 draft master07: each function reads `$subsumes`'s outcome by its
    // own row, with `system` and `version` sent.
    #[tokio::test]
    async fn each_subsumption_function_reads_the_outcome_by_its_row() {
        let rows = [
            ("equivalent", [true, true, true]),
            ("subsumes", [true, false, false]),
            ("subsumed-by", [false, true, false]),
            ("not-subsumed", [false, false, false]),
        ];
        for (code, expected) in rows {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/fhir/CodeSystem/$subsumes"))
                .and(body_string_contains("version/20260101"))
                .and(body_string_contains("372862008"))
                .and(body_string_contains("372756006"))
                .respond_with(json(
                    200,
                    &parameters("outcome", &format!(r#""valueCode":"{code}""#)),
                ))
                .mount(&server)
                .await;
            let port = adapter(&server);
            let mut found = [false; 3];
            for (slot, function) in found.iter_mut().zip([
                Function::Subsumes,
                Function::SubsumedBy,
                Function::Equivalent,
            ]) {
                let answer = port.ask(&pair(function)).await.unwrap();
                assert_eq!(
                    "http://snomed.info/sct/900000000000207008/version/20260101",
                    answer.version
                );
                *slot = answer.holds;
            }
            assert_eq!(expected, found, "{code}");
        }
    }
}
