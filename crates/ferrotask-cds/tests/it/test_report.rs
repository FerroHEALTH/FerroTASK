// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluation service's `run_tests` (CDS 3.0.0 draft master10) over the
//! example module: the `TEST_REPORT` of every case, each case's differences
//! in the order it runs and its result as the trace (master11, "The test
//! report").

#![expect(
    clippy::disallowed_types,
    reason = "a report is read as JSON, the wire seam it is answered at"
)]

use ferrotask_cds::suite::{self, Expectation};
use serde_json::{Value, json};

use crate::evaluation::{engine, loaded};
use crate::fixture::{example, variant};

/// The example's report after `change`, and its JSON form.
async fn report(change: impl FnOnce(&mut Value)) -> (suite::TestReport, Value) {
    let report = suite::report(&loaded(&variant(change)), &engine()).await;
    let written = serde_json::to_value(&report).expect("a report writes as JSON");
    (report, written)
}

// NOTE: CDS 3.0.0 draft master11, TEST_REPORT and TEST_CASE_RESULT: every case passes and carries its EVALUATION_RESULT as its trace.
#[tokio::test]
async fn every_case_of_the_example_passes_with_its_result_as_the_trace() {
    let (report, written) = report(|_| {}).await;
    assert_eq!(3, report.cases.len());
    assert_eq!("TEST_REPORT", written["_type"]);
    assert_eq!(example()["id"], written["module"]);
    assert_eq!("2026a", written["tzdb_version"]);
    for case in written["cases"].as_array().expect("cases") {
        assert_eq!("TEST_CASE_RESULT", case["_type"], "{case}");
        assert_eq!(json!(true), case["passed"], "{case}");
        assert!(case.get("differences").is_none(), "{case}");
        assert!(case.get("refusal").is_none(), "{case}");
        assert_eq!("EVALUATION_RESULT", case["result"]["_type"], "{case}");
        assert_eq!("completed", case["result"]["status"], "{case}");
        assert!(
            !case["result"]["rule_outcomes"]
                .as_array()
                .expect("rule outcomes")
                .is_empty(),
            "the trace holds every rule's outcome: {case}"
        );
    }
}

// NOTE: CDS 3.0.0 draft master11, "The test report": the differences follow the comparison rules' order, so the first is the first step that differs.
#[tokio::test]
async fn a_failing_case_names_its_first_differing_step_first() {
    let (report, written) = report(|module| {
        module["test_cases"][0]["expected_status"] = "data_required".into();
        module["test_cases"][0]["expected_outputs"][0]["value"] = "5".into();
    })
    .await;
    let failing = report.cases.first().expect("a case");
    assert!(!failing.passed());
    let kinds: Vec<(Expectation, Option<&str>)> = failing
        .differences
        .iter()
        .map(|difference| (difference.expectation, difference.name.as_deref()))
        .collect();
    assert_eq!(
        vec![
            (Expectation::Status, None),
            (Expectation::Output, Some("cha2ds2_vasc"))
        ],
        kinds
    );
    let case = &written["cases"][0];
    assert_eq!(json!(false), case["passed"]);
    assert_eq!("TEST_DIFFERENCE", case["differences"][0]["_type"]);
    assert_eq!("status", case["differences"][0]["expectation"]);
    assert_eq!("output", case["differences"][1]["expectation"]);
    assert_eq!("cha2ds2_vasc", case["differences"][1]["name"]);
    assert_eq!(
        "EVALUATION_RESULT", case["result"]["_type"],
        "a failing case still carries its trace"
    );
    assert!(
        report.cases.iter().skip(1).all(suite::CaseReport::passed),
        "the other cases pass"
    );
}

// NOTE: CDS 3.0.0 draft master11, "How a case runs" step 3: a call no answer matches makes the case fail, whatever its stated status.
#[tokio::test]
async fn a_question_no_fixture_answers_fails_the_case_as_a_terminology_difference() {
    let (report, written) = report(|module| {
        let case = module["test_cases"][0].as_object_mut().expect("a case");
        for key in [
            "terminology",
            "expected_outputs",
            "expected_rule_outcomes",
            "expected_table_outcomes",
            "expected_cards",
            "expected_actions",
        ] {
            case.remove(key);
        }
        case.insert("expected_status".to_owned(), "failed".into());
    })
    .await;
    let failing = report.cases.first().expect("a case");
    assert_eq!(
        vec![Expectation::Terminology],
        failing
            .differences
            .iter()
            .map(|difference| difference.expectation)
            .collect::<Vec<_>>(),
        "{:?}",
        failing.failures()
    );
    let message = written["cases"][0]["differences"][0]["message"]
        .as_str()
        .expect("a message");
    assert!(message.contains("in_value_set"), "{message}");
    assert_eq!("failed", written["cases"][0]["result"]["status"]);
}

// NOTE: CDS 3.0.0 draft master11, Comparison rules, Expected refusal: a refused request runs no evaluation, so its case carries its code and no result.
#[tokio::test]
async fn a_case_whose_request_is_refused_carries_its_code_and_no_result() {
    let (report, written) = report(|module| {
        let case = module["test_cases"][1].as_object_mut().expect("a case");
        case.retain(|key, _| !key.starts_with("expected_"));
        case.insert("clinical_use".to_owned(), true.into());
        case.insert("expected_refusal".to_owned(), "R-NOT-CLINICAL".into());
    })
    .await;
    let refused = report.cases.get(1).expect("a second case");
    assert!(refused.passed(), "{:?}", refused.failures());
    assert_eq!(Some("R-NOT-CLINICAL"), refused.refusal.as_deref());
    assert!(refused.result.is_none());
    assert_eq!("R-NOT-CLINICAL", written["cases"][1]["refusal"]);
    assert!(written["cases"][1].get("result").is_none());
}

// NOTE: CDS 3.0.0 draft master10, "The evaluation service": a module with no test case gets a report with no case.
#[tokio::test]
async fn a_module_with_no_test_case_reports_no_case() {
    let (report, written) = report(|module| {
        module
            .as_object_mut()
            .expect("a module")
            .remove("test_cases");
    })
    .await;
    assert_eq!(0, report.cases.len());
    assert_eq!("TEST_REPORT", written["_type"]);
    assert!(written.get("cases").is_none(), "{written}");
}
