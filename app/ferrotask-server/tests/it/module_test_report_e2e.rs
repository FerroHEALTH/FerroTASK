// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The test run of a decision module, `POST /test_report` and `GET
//! /definition/{module_id}/test_report` (CDS 3.0.0 draft master10, "The
//! evaluation service", `run_tests`; master11, "The test report"; master14,
//! the resource table and rule C5; `docs/architecture.md` section 11.1), over
//! the store and the reference CDR: a passing case, a failing case naming its
//! first differing expectation, a module whose test case is malformed refused
//! at load, a module with no test case, and the report of a loaded module.
//! No test run stores an artefact or writes a journal entry. Each case says
//! it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "the API's bodies are read and written as JSON, the wire seam"
)]

use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::api_e2e::case;
use crate::module_dry_run_e2e::held;
use crate::module_load_e2e::module;
use crate::settings_e2e::admitted;

/// A synthetic test case of the e2e module, with no composition, stating
/// `expected` beside its status.
fn test_case(name: &str, expected: &Value) -> Value {
    let mut case = json!({
        "_type": "TEST_CASE",
        "name": name,
        "instant": {"_type": "Iso8601_date_time", "value": "2027-03-01T09:00:00+01:00"},
        "time_zone": "Europe/Amsterdam",
        "clinical_use": false,
        "expected_status": "completed"
    });
    for (key, value) in expected.as_object().unwrap() {
        case[key] = value.clone();
    }
    case
}

/// The e2e module carrying `cases`.
fn with_cases(cases: &[Value]) -> Value {
    let mut tested = module();
    tested["test_cases"] = json!(cases);
    tested
}

#[tokio::test]
async fn a_posted_module_whose_case_passes_answers_it_passed_and_stores_nothing() {
    const CASE: &str = "a_posted_module_whose_case_passes_answers_it_passed_and_stores_nothing";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    let before = held(&case).await;
    let posted = with_cases(&[test_case("no_notes_completes", &json!({}))]);
    let (status, report) = case.post("/test_report", &posted).await;
    assert_eq!(StatusCode::OK, status, "{report}");
    assert_eq!("TEST_REPORT", report["_type"], "{report}");
    assert_eq!(posted["id"], report["module"], "{report}");
    let only = &report["cases"][0];
    assert_eq!("no_notes_completes", only["name"], "{report}");
    assert_eq!(json!(true), only["passed"], "{report}");
    assert!(only.get("differences").is_none(), "{report}");
    assert_eq!("EVALUATION_RESULT", only["result"]["_type"], "{report}");
    assert_eq!(
        before,
        held(&case).await,
        "a test run stores no artefact and writes no journal entry"
    );
}

#[tokio::test]
async fn a_failing_case_names_its_first_differing_expectation() {
    const CASE: &str = "a_failing_case_names_its_first_differing_expectation";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    let expected = json!({"expected_outputs": [{
        "_type": "OUTPUT_VALUE",
        "name": "note_count",
        "state": "present",
        "value": 7
    }]});
    let posted = with_cases(&[test_case("seven_notes", &expected)]);
    let (status, report) = case.post("/test_report", &posted).await;
    assert_eq!(StatusCode::OK, status, "{report}");
    let failing = &report["cases"][0];
    assert_eq!(json!(false), failing["passed"], "{report}");
    assert_eq!(
        "output", failing["differences"][0]["expectation"],
        "{report}"
    );
    assert_eq!("note_count", failing["differences"][0]["name"], "{report}");
    assert_eq!(
        "EVALUATION_RESULT", failing["result"]["_type"],
        "a failing case carries its trace: {report}"
    );
}

#[tokio::test]
async fn a_module_with_a_malformed_test_case_is_refused_with_its_load_code() {
    const CASE: &str = "a_module_with_a_malformed_test_case_is_refused_with_its_load_code";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    let malformed = test_case(
        "an_answer_no_fixture_gives",
        &json!({"terminology": [{
            "_type": "TERMINOLOGY_FIXTURE",
            "function": "in_value_set",
            "code_a": "http://snomed.info/sct|1000001",
            "value_set": "notes",
            "answer": "maybe"
        }]}),
    );
    let (status, refused) = case.post("/test_report", &with_cases(&[malformed])).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let codes = refused["codes"].as_array().unwrap();
    assert!(
        codes.contains(&json!({"terminology": "openehr_cds", "code": "L-JSON-SHAPE"})),
        "{refused}"
    );
    assert!(refused.get("cases").is_none(), "no case runs: {refused}");
}

#[tokio::test]
async fn a_module_with_no_test_case_answers_a_report_with_no_case() {
    const CASE: &str = "a_module_with_no_test_case_answers_a_report_with_no_case";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    let (status, report) = case.post("/test_report", &module()).await;
    assert_eq!(StatusCode::OK, status, "{report}");
    assert_eq!("TEST_REPORT", report["_type"], "{report}");
    assert!(report.get("cases").is_none(), "{report}");
}

#[tokio::test]
async fn a_loaded_module_answers_the_report_of_its_cases_and_an_unloaded_one_b_not_found() {
    const CASE: &str =
        "a_loaded_module_answers_the_report_of_its_cases_and_an_unloaded_one_b_not_found";
    if !admitted(CASE) {
        return;
    }
    let case = Box::pin(case()).await;
    let loaded = with_cases(&[test_case("no_notes_completes", &json!({}))]);
    let id = loaded["id"]["value"].as_str().unwrap().to_owned();
    let path = format!("/definition/{id}/test_report");
    let (status, refused) = case.get(&path).await;
    assert_eq!(StatusCode::NOT_FOUND, status, "{refused}");
    assert_eq!(
        json!([{"terminology": "openehr_cds", "code": "B-NOT-FOUND"}]),
        refused["codes"],
        "{refused}"
    );
    let (status, stored) = case.post("/definition", &loaded).await;
    assert_eq!(StatusCode::CREATED, status, "{stored}");
    let (status, report) = case.get(&path).await;
    assert_eq!(StatusCode::OK, status, "{report}");
    assert_eq!(loaded["id"], report["module"], "{report}");
    assert_eq!(json!(true), report["cases"][0]["passed"], "{report}");
}
