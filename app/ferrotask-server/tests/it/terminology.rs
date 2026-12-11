// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The terminology adapter over `ferrobridge-term`, against a `wiremock`
//! FHIR R4 terminology server.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use axum::http::StatusCode;
use ferrobridge_term::client::Client;
use ferrobridge_term::config::{Config as ClientConfig, RetryPolicy, WireVersion};
use ferrotask_engine::terminology::Subsumption;
use ferrotask_engine::terminology::TerminologyPort;
use ferrotask_engine::terminology::compile::{LoadError, Refusal, TermBindings, compile};
use ferrotask_engine::terminology::evaluate::{Answer, Operation, Tested, Unknown, is_a};
use ferrotask_engine::terminology::mapping::{SystemEntry, SystemMapping};
use ferrotask_server::terminology::ServerTerminology;
use wiremock::matchers::{body_string_contains, method, path};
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

#[tokio::test]
async fn subsumes_sends_both_codes_and_reads_the_outcome() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/fhir/CodeSystem/$subsumes"))
        .and(body_string_contains("\"codeA\""))
        .and(body_string_contains("372862008"))
        .and(body_string_contains("372756006"))
        .respond_with(json(
            200,
            &parameters("outcome", r#""valueCode":"subsumes""#),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let answer = adapter(&server)
        .subsumes(SCT, "372862008", "372756006")
        .await
        .unwrap();
    assert_eq!(Subsumption::Subsumes, answer, "the outcome code is read");
}

#[tokio::test]
async fn an_is_a_over_a_code_is_answered_by_the_server() {
    let server = MockServer::start().await;
    mount(
        &server,
        "CodeSystem/$subsumes",
        json(200, &parameters("outcome", r#""valueCode":"not-subsumed""#)),
    )
    .await;
    let port = adapter(&server);
    let bindings = TermBindings::new().with(
        "SNOMED-CT",
        "gt0020",
        vec!["SNOMED-CT::372862008".to_owned()],
        "/terminology/term_bindings/SNOMED-CT/bindings/gt0020/codes",
    );
    let reached = BTreeSet::from(["gt0020".to_owned()]);
    let mapping = SystemMapping::shipped();
    let compiled = compile(&bindings, &reached, &mapping, false, &port)
        .await
        .unwrap();
    let value = Tested::Coded {
        terminology_id: "SNOMED CT",
        code: "73211009",
    };
    let answer = is_a(&compiled, "gt0020", value, &port).await.unwrap();
    assert_eq!(Answer::False, answer, "not-subsumed is false");
}

#[tokio::test]
async fn a_code_uri_asks_subsumes_and_several_codes_combine_as_any_of() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/fhir/CodeSystem/$subsumes"))
        .and(body_string_contains(r#""valueCode":"I48""#))
        .respond_with(json(
            200,
            &parameters("outcome", r#""valueCode":"not-subsumed""#),
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/fhir/CodeSystem/$subsumes"))
        .and(body_string_contains(r#""valueCode":"I49""#))
        .respond_with(json(
            200,
            &parameters("outcome", r#""valueCode":"subsumes""#),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let port = adapter(&server);
    let entries = BTreeMap::from([(
        "ICD10".to_owned(),
        SystemEntry::new("http://hl7.org/fhir/sid/icd-10")
            .with_code_prefix("http://who.int/icd10/id/"),
    )]);
    let mapping = SystemMapping::deployed(Some("test-prefix"), entries).unwrap();
    let bindings = TermBindings::new().with(
        "ICD10",
        "gt0105",
        vec![
            "http://who.int/icd10/id/I48".to_owned(),
            "ICD10::I49".to_owned(),
        ],
        "/terminology/term_bindings/ICD10/bindings/gt0105/codes",
    );
    let reached = BTreeSet::from(["gt0105".to_owned()]);
    let compiled = compile(&bindings, &reached, &mapping, false, &port)
        .await
        .unwrap();
    let value = Tested::Coded {
        terminology_id: "ICD-10",
        code: "I49.1",
    };
    let answer = is_a(&compiled, "gt0105", value, &port).await.unwrap();
    assert_eq!(Answer::True, answer, "the second code answers true");
    let loinc = Tested::Coded {
        terminology_id: "LOINC",
        code: "2160-0",
    };
    let other = is_a(&compiled, "gt0105", loinc, &port).await.unwrap();
    assert!(
        matches!(other, Answer::Unknown(Unknown::NoBinding { .. })),
        "a LOINC value against an ICD-10-only gt-code: {other:?}"
    );
    assert_eq!(
        2,
        server.received_requests().await.unwrap().len(),
        "the LOINC value made no call"
    );
}

#[tokio::test]
async fn a_refused_subsumes_is_a_typed_failure_with_status_and_body() {
    let server = MockServer::start().await;
    let body = outcome("not-found", Some("unknown"));
    mount(&server, "CodeSystem/$subsumes", json(422, &body)).await;
    let port = adapter(&server);
    let error = port.subsumes(SCT, "1", "2").await.unwrap_err();
    assert_eq!(
        Some(StatusCode::UNPROCESSABLE_ENTITY),
        error.status(),
        "the status"
    );
    let upstream = error.upstream().unwrap();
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
async fn a_server_failure_fails_the_is_a_never_false() {
    let server = MockServer::start().await;
    mount(
        &server,
        "CodeSystem/$subsumes",
        json(500, &outcome("exception", None)),
    )
    .await;
    let port = adapter(&server);
    let bindings = TermBindings::new().with(
        "SNOMED-CT",
        "gt0020",
        vec!["SNOMED-CT::372862008".to_owned()],
        "/terminology/term_bindings/SNOMED-CT/bindings/gt0020/codes",
    );
    let reached = BTreeSet::from(["gt0020".to_owned()]);
    let mapping = SystemMapping::shipped();
    let compiled = compile(&bindings, &reached, &mapping, false, &port)
        .await
        .unwrap();
    let value = Tested::Coded {
        terminology_id: "SNOMED-CT",
        code: "73211009",
    };
    let error = is_a(&compiled, "gt0020", value, &port).await.unwrap_err();
    assert_eq!(Operation::Subsumes, error.operation(), "the operation");
    assert_eq!(
        Some(StatusCode::INTERNAL_SERVER_ERROR),
        error.call().status(),
        "the upstream status"
    );
}

#[tokio::test]
async fn validate_code_reads_the_result() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/fhir/ValueSet/$validate-code"))
        .and(body_string_contains("fhir_vs=ecl"))
        .respond_with(json(200, &parameters("result", r#""valueBoolean":true"#)))
        .mount(&server)
        .await;
    let member = adapter(&server)
        .validate_code(
            "http://snomed.info/sct?fhir_vs=ecl/<<372862008",
            SCT,
            "372756006",
        )
        .await
        .unwrap();
    assert!(member, "result true is a member");
}

#[tokio::test]
async fn an_unsupported_value_set_on_validate_code_is_a_typed_failure() {
    let server = MockServer::start().await;
    mount(
        &server,
        "ValueSet/$validate-code",
        json(404, &outcome("not-found", Some("not-found"))),
    )
    .await;
    let error = adapter(&server)
        .validate_code("http://example.org/fhir/ValueSet/none", SCT, "1")
        .await
        .unwrap_err();
    assert_eq!(
        Some(StatusCode::NOT_FOUND),
        error.status(),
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

async fn validate(body: &str) -> Result<bool, ferrotask_server::terminology::TerminologyError> {
    let server = MockServer::start().await;
    mount(&server, "ValueSet/$validate-code", json(200, body)).await;
    adapter(&server)
        .validate_code("http://example.org/fhir/ValueSet/vs", SCT, "1")
        .await
}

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
        matches!(
            error,
            ferrotask_server::terminology::TerminologyError::Unchecked { .. }
        ),
        "never not-a-member"
    );
}

#[tokio::test]
async fn an_unknown_value_set_answered_with_200_fails_the_is_a_never_false() {
    let server = MockServer::start().await;
    mount(
        &server,
        "ValueSet/$validate-code",
        json(
            200,
            &not_valid(&issues("error", "not-found", Some("not-found"))),
        ),
    )
    .await;
    let port = adapter(&server);
    let bindings = TermBindings::new().with(
        "SNOMED-CT",
        "gt0030",
        vec!["http://snomed.info/sct?fhir_vs=refset/999".to_owned()],
        "/terminology/term_bindings/SNOMED-CT/bindings/gt0030/codes",
    );
    let reached = BTreeSet::from(["gt0030".to_owned()]);
    let compiled = compile(&bindings, &reached, &SystemMapping::shipped(), false, &port)
        .await
        .unwrap();
    let value = Tested::Coded {
        terminology_id: "SNOMED-CT",
        code: "73211009",
    };
    let error = is_a(&compiled, "gt0030", value, &port).await.unwrap_err();
    assert_eq!(Operation::ValidateCode, error.operation(), "the operation");
    assert!(
        error.call().unchecked_outcome().is_some(),
        "the outcome is carried"
    );
}

#[tokio::test]
async fn expand_with_count_zero_tells_a_known_value_set_from_an_unknown_one() {
    let known = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/fhir/ValueSet/$expand"))
        .and(body_string_contains("\"count\""))
        .respond_with(json(
            200,
            r#"{"resourceType":"ValueSet","status":"active","expansion":{"timestamp":"2026-12-09T00:00:00Z","total":12}}"#,
        ))
        .mount(&known)
        .await;
    assert!(
        adapter(&known)
            .value_set_known("http://example.org/fhir/ValueSet/a")
            .await
            .unwrap(),
        "an expansion is a known value set"
    );
    let unknown = MockServer::start().await;
    mount(
        &unknown,
        "ValueSet/$expand",
        json(404, &outcome("not-found", Some("not-found"))),
    )
    .await;
    let port = adapter(&unknown);
    assert!(
        !port
            .value_set_known("http://example.org/fhir/ValueSet/a")
            .await
            .unwrap(),
        "not-found is an unknown value set"
    );
    let bindings = TermBindings::new().with(
        "SNOMED-CT",
        "gt0020",
        vec!["http://example.org/fhir/ValueSet/a".to_owned()],
        "/terminology/term_bindings/SNOMED-CT/bindings/gt0020/codes",
    );
    let reached = BTreeSet::from(["gt0020".to_owned()]);
    let mapping = SystemMapping::shipped();
    let refused = compile(&bindings, &reached, &mapping, false, &port)
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, LoadError::Refused(r) if matches!(r.as_slice(), [Refusal::UnknownValueSet { .. }])),
        "refused at load: {refused:?}"
    );
}

#[tokio::test]
async fn a_failed_expand_is_a_typed_failure() {
    let server = MockServer::start().await;
    mount(
        &server,
        "ValueSet/$expand",
        json(422, &outcome("too-costly", Some("too-costly"))),
    )
    .await;
    let error = adapter(&server)
        .value_set_known("http://example.org/fhir/ValueSet/a")
        .await
        .unwrap_err();
    assert_eq!(
        Some(StatusCode::UNPROCESSABLE_ENTITY),
        error.status(),
        "the status"
    );
}

#[tokio::test]
async fn translate_keeps_the_equivalent_matches_in_the_target_system() {
    let server = MockServer::start().await;
    let body = r#"{"resourceType":"Parameters","parameter":[
        {"name":"result","valueBoolean":true},
        {"name":"match","part":[{"name":"equivalence","valueCode":"equivalent"},{"name":"concept","valueCoding":{"system":"urn:oid:1.2.208.176.2.1","code":"NPU01796"}}]},
        {"name":"match","part":[{"name":"equivalence","valueCode":"wider"},{"name":"concept","valueCoding":{"system":"urn:oid:1.2.208.176.2.1","code":"NPU00000"}}]}
    ]}"#;
    mount(&server, "ConceptMap/$translate", json(200, body)).await;
    let codes = adapter(&server)
        .translate("http://loinc.org", "2160-0", "urn:oid:1.2.208.176.2.1")
        .await
        .unwrap();
    assert_eq!(
        vec!["NPU01796".to_owned()],
        codes,
        "only the equivalent match"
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
