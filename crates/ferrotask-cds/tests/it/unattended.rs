// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A test case's unattended acts (CDS 3.0.0 draft master11, "Comparison
//! rules", Unattended acts): the outputs the case's ceiling and its
//! `authorised_outputs` let the engine act on are judged by master03's
//! checks and compared with `expected_unattended`, passing or failing on it.

#![expect(
    clippy::disallowed_types,
    reason = "the tests build module variants on their JSON form"
)]

use ferrotask_cds::canonical::DigestAlgorithm;
use ferrotask_cds::suite;
use serde_json::{Value, json};

use crate::evaluation::{engine, loaded};
use crate::fixture::variant;

/// The digest of the operational template the example pins, as the
/// fixture CDR serves it.
fn template_digest() -> String {
    let bytes = std::fs::read(format!(
        "{}/tests/fixtures/templates/stroke_risk_score.opt",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("fixture");
    DigestAlgorithm::Sha256.hex(&bytes)
}

/// The example with an `unattended_derived` ceiling and a digest on its
/// operational template pin, and one case: the first, with `case` applied.
fn module(case: impl FnOnce(&mut Value)) -> Value {
    variant(|module| {
        module["automation_ceiling"] = json!("unattended_derived");
        module["dependencies"]["artefacts"][1]["digest"] =
            json!({"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": template_digest()});
        let mut first = module["test_cases"][0].clone();
        first["deployment_ceiling"] = json!("unattended_derived");
        case(&mut first);
        module["test_cases"] = json!([first]);
    })
}

/// Runs the one case of `module` with an authorisation of `authorised`,
/// expecting `expected` unattended, and returns its failures.
async fn failures(
    case: impl FnOnce(&mut Value),
    authorised: &[&str],
    expected: &[&str],
) -> Vec<String> {
    let mut module = module(case);
    let first = &mut module["test_cases"][0];
    if !expected.is_empty() {
        first["expected_unattended"] = json!(expected);
    }
    if !authorised.is_empty() {
        first["authorised_outputs"] = json!(authorised);
    }
    let reports = suite::run(&loaded(&module), &engine()).await;
    reports[0].failures.clone()
}

fn none(_: &mut Value) {}

const SCORE: &[&str] = &["cha2ds2_vasc"];

#[tokio::test]
async fn an_allowed_act_passes_when_expected_and_fails_when_not() {
    assert_eq!(Vec::<String>::new(), failures(none, SCORE, SCORE).await);
    assert_eq!(
        vec![r#"unattended ["cha2ds2_vasc"], expected []"#.to_owned()],
        failures(none, SCORE, &[]).await
    );
}

/// Asserts that the case acts on nothing: it passes expecting none and
/// fails expecting the output.
async fn refused(case: fn(&mut Value), authorised: &[&str]) {
    assert_eq!(Vec::<String>::new(), failures(case, authorised, &[]).await);
    assert_eq!(
        vec![r#"unattended [], expected ["cha2ds2_vasc"]"#.to_owned()],
        failures(case, authorised, SCORE).await
    );
}

#[tokio::test]
async fn a_ceiling_a_proposal_deployment_acts_on_nothing() {
    refused(|case| case["deployment_ceiling"] = json!("proposal"), SCORE).await;
}

#[tokio::test]
async fn an_output_no_authorisation_covers_acts_on_nothing() {
    refused(none, &[]).await;
    refused(none, &["other"]).await;
}

#[tokio::test]
async fn a_template_pin_without_a_digest_binds_no_authorisation() {
    let mut module = module(none);
    module["dependencies"]["artefacts"][1]
        .as_object_mut()
        .expect("a pin")
        .remove("digest");
    module["test_cases"][0]["authorised_outputs"] = json!(SCORE);
    module["test_cases"][0]["expected_unattended"] = json!(SCORE);
    let reports = suite::run(&loaded(&module), &engine()).await;
    assert_eq!(
        vec![r#"unattended [], expected ["cha2ds2_vasc"]"#.to_owned()],
        reports[0].failures
    );
}

#[tokio::test]
async fn a_value_or_inputs_not_present_acts_on_nothing() {
    // NOTE: CDS draft master03: with `sex` left out the output is not computed, so its value is not present.
    refused(
        |case| {
            case.as_object_mut().expect("a case").remove("inputs");
            case.as_object_mut()
                .expect("a case")
                .remove("expected_outputs");
            case.as_object_mut()
                .expect("a case")
                .remove("expected_status");
            case.as_object_mut()
                .expect("a case")
                .remove("expected_rule_outcomes");
            case.as_object_mut()
                .expect("a case")
                .remove("expected_table_outcomes");
            case.as_object_mut()
                .expect("a case")
                .remove("expected_cards");
        },
        SCORE,
    )
    .await;
}

// NOTE: CDS draft master03: a module may not ceil an output of another class at
// `unattended_derived`, so A-KIND is reached under a `proposal` ceiling, before A-CEILING.
#[tokio::test]
async fn a_kind_an_action_class_other_than_score_acts_on_nothing() {
    let mut module = module(none);
    module["outputs"][0]["action_class"] = json!("observation_note");
    module["automation_ceiling"] = json!("proposal");
    module["test_cases"][0]["deployment_ceiling"] = json!("proposal");
    module["test_cases"][0]["authorised_outputs"] = json!(SCORE);
    let reports = suite::run(&loaded(&module), &engine()).await;
    assert_eq!(Vec::<String>::new(), reports[0].failures);
}
