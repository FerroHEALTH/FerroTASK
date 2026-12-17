// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The evaluation of the draft's example module: its own test suites
//! (CDS 3.0.0 draft master11) pass, and the same request gives the same
//! result on every run.

use ferrotask_cds::evaluate::Engine;
use ferrotask_cds::set::{LoadedModule, ModuleSet};
use ferrotask_cds::suite;
use ferrotask_cds::trust::Keyring;
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;
use std::sync::Arc;
use uuid::Uuid;

use crate::fixture::{example, load_into};

/// The example module, loaded.
#[expect(
    clippy::disallowed_types,
    reason = "the tests build module variants on their JSON form"
)]
pub(crate) fn loaded(module: &serde_json::Value) -> Arc<LoadedModule> {
    let mut set = ModuleSet::default();
    load_into(&mut set, module, &Keyring::default()).expect("loads");
    let id = module["id"]["value"].as_str().expect("an id");
    Arc::clone(set.get(id).expect("loaded"))
}

/// The engine the suite names.
pub(crate) fn engine() -> Engine {
    Engine {
        uid: Uuid::from_u128(0x5a1b_4c3e_9d2f_4e61_8a7b_0c1d_2e3f_4a5b),
        name: "ferrotask-cds test".to_owned(),
        tzdb_version: "2026a".to_owned(),
    }
}

// NOTE: CDS 3.0.0 draft master11, How a case runs: every case of the example's own
// suites passes on the engine that evaluates it.
#[tokio::test]
async fn the_example_module_passes_its_own_test_suites() {
    let module = loaded(&example());
    let reports = suite::run(&module, &engine()).await;
    assert_eq!(reports.len(), 3, "the example has three cases");
    for report in &reports {
        assert!(report.passed(), "{}: {:?}", report.case, report.failures);
    }
}

// NOTE: CDS 3.0.0 draft master11, Comparison rules: a case whose stated output differs
// from the evaluation fails.
#[tokio::test]
async fn a_case_with_a_wrong_expectation_fails() {
    let module = loaded(&crate::fixture::variant(|module| {
        module["test_cases"][0]["expected_outputs"][0]["value"] = "5".into();
        module["test_cases"][1]["expected_rule_outcomes"][0]["outcome"] = "fired".into();
    }));
    let reports = suite::run(&module, &engine()).await;
    let failed: Vec<&str> = reports
        .iter()
        .filter(|report| !report.passed())
        .map(|report| report.case.as_str())
        .collect();
    assert_eq!(
        failed,
        ["female_76_af_hypertension", "male_day_before_65th_birthday"]
    );
}

/// Evaluates the first case of the example over its own compositions and
/// answers.
async fn first_case() -> EvaluationResult {
    evaluate_case(&loaded(&example()), 0).await
}

/// Evaluates case `index` of `module`'s first suite over its compositions
/// and answers.
pub(crate) async fn evaluate_case(module: &LoadedModule, index: usize) -> EvaluationResult {
    evaluate_case_rendering(module, index).await.result
}

/// Evaluates case `index` as [`evaluate_case`] does, with the display forms
/// of its cards' placeholders.
pub(crate) async fn evaluate_case_rendering(
    module: &LoadedModule,
    index: usize,
) -> ferrotask_cds::evaluate::Evaluation {
    use ferrotask_cds::evaluate::request::admit;
    use ferrotask_cds::evaluate::retrieve::Ehr;
    use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;

    let case = &module.module().test_cases.as_ref().expect("cases")[index];
    let request = EvaluationRequest {
        module: Some(module.module().id.clone()),
        subject: openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId::new(
            Uuid::nil().to_string(),
        )
        .expect("an id"),
        instant: case.instant.clone(),
        time_zone: case.time_zone.clone(),
        inputs: case.inputs.clone(),
        parameters: None,
        clinical_use: false,
        requested_by: "test".to_owned(),
        requested_time: case.instant.clone(),
        request_id: None,
        record: None,
        context: None,
    };
    let admitted = admit(module, request, &std::collections::BTreeMap::new()).expect("admitted");
    let mut ehr = Ehr::default();
    for composition in case.compositions.iter().flatten() {
        let version = composition.uid.as_ref().expect("a version uid").value();
        let version = openehr_base::v1_3::base_types::identification::object_version_id::ObjectVersionId::new(
            version.to_owned(),
        )
        .expect("an OBJECT_VERSION_ID");
        ehr.add(&version, composition).expect("a composition");
    }
    let answers = suite::Fixtures::of(case);
    ferrotask_cds::evaluate::evaluate_rendering(module, &admitted, &ehr, &answers, &engine()).await
}

#[tokio::test]
async fn the_first_case_records_its_rows_answers_and_card() {
    let result = first_case().await;
    let inputs = result.inputs.as_deref().expect("rows kept");
    assert_eq!(inputs.len(), 2, "both diagnoses are kept");
    assert!(inputs.iter().all(|input| input.digest.value.len() == 64));
    let answered: Vec<(&str, i32)> = result
        .terminology
        .iter()
        .flatten()
        .map(|answer| (answer.reference.as_str(), answer.calls))
        .collect();
    // NOTE: CDS 3.0.0 draft master04 rule 7: `there_exists` is `True` at the first item
    // that gives `True`, so `has_af` asks once.
    assert_eq!(
        answered,
        [
            ("af", 1),
            ("chf", 2),
            ("diabetes", 2),
            ("hypertension", 2),
            ("stroke_tia_te", 2),
            ("vascular", 2)
        ]
    );
    let cards = result.cards.as_deref().expect("a card");
    assert_eq!(cards[0].name, "anticoagulation_card");
    assert_eq!(
        cards[0].uuid,
        Uuid::new_v5(&engine().uid, b"anticoagulation_card").to_string(),
        "a version 5 UUID from the result's uid and the card's name"
    );
}

// NOTE: CDS 3.0.0 draft master02, Execution model: the same module, request, data and
// answers give the same result.
#[tokio::test]
async fn the_same_inputs_give_the_same_result() {
    assert_eq!(first_case().await, first_case().await);
}

// NOTE: CDS 3.0.0 draft master11, Comparison rules, Expected refusal: a case states the
// request refusal code, and no evaluation runs.
#[tokio::test]
async fn an_expected_refusal_is_honoured() {
    let module = loaded(&crate::fixture::variant(|module| {
        let case = &mut module["test_cases"][0];
        case["clinical_use"] = true.into();
        case["expected_refusal"] = "R-NOT-CLINICAL".into();
        for key in [
            "expected_status",
            "expected_outputs",
            "expected_table_outcomes",
            "expected_rule_outcomes",
            "expected_cards",
        ] {
            case.as_object_mut().expect("a case").remove(key);
        }
        module["test_cases"][1]["clinical_use"] = true.into();
    }));
    let reports = suite::run(&module, &engine()).await;
    let failures: Vec<(&str, &[String])> = reports
        .iter()
        .map(|r| (r.case.as_str(), r.failures.as_slice()))
        .collect();
    assert!(reports[0].passed(), "{failures:?}");
    assert_eq!(
        reports[1].failures,
        ["refused with R-NOT-CLINICAL"],
        "a clinical request for a release candidate is refused"
    );
}

// NOTE: CDS 3.0.0 draft master07, Terminology references, and master12, Terminology codes: an output
// of type Terminology_code is the BASE class with the first `openehr_ids` value and the reference's version.
#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "an output value is compared on its JSON form"
)]
async fn a_terminology_code_output_is_written_as_the_base_class() {
    let module = crate::fixture::variant(|module| {
        for (name, code) in [("risk_code", "#bleeding_risk"), ("sex_code", "#male")] {
            crate::fixture::add_term(module, name);
            crate::fixture::push(
                module,
                "outputs",
                serde_json::json!({
                    "_type": "OUTPUT_DEFINITION",
                    "name": name,
                    "type": "Terminology_code",
                    "expression": code
                }),
            );
        }
    });
    let result = evaluate_case(&loaded(&module), 0).await;
    let written = |name: &str| {
        let output = result
            .outputs
            .iter()
            .flatten()
            .find(|output| output.name == name)
            .expect("the output");
        serde_json::to_value(output.value.as_deref().expect("a value")).expect("JSON")
    };
    assert_eq!(
        serde_json::json!({
            "_type": "Terminology_code",
            "terminology_id": "SNOMED-CT",
            "terminology_version": "http://snomed.info/sct/900000000000207008/version/20260101",
            "code_string": "282186006"
        }),
        written("risk_code")
    );
    assert_eq!(
        serde_json::json!({
            "_type": "Terminology_code",
            "terminology_id": "administrative_gender",
            "terminology_version": "4.0.1",
            "code_string": "male"
        }),
        written("sex_code")
    );
}
