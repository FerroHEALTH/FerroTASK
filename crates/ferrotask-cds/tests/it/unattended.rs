// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A test case's unattended acts (CDS 3.0.0 draft master11, "Comparison
//! rules", Unattended acts): the outputs the case's ceiling and grant let
//! the engine act on are judged by master03's checks and compared with
//! `expected_unattended`, passing or failing on it.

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
        module["intended_use"]["automation_ceiling"] = json!("unattended_derived");
        module["dependencies"]["artefacts"][1]["digest"] =
            json!({"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": template_digest()});
        let mut first = module["test_suites"][0]["cases"][0].clone();
        first["deployment_ceiling"] = json!("unattended_derived");
        case(&mut first);
        module["test_suites"] = json!([{
            "_type": "TEST_SUITE",
            "name": "unattended",
            "cases": [first]
        }]);
    })
}

/// A grant of the output `cha2ds2_vasc` bound to `module` as it stands
/// without the grant, with `change` applied.
fn grant(module: &Value, change: impl FnOnce(&mut Value)) -> Value {
    let digest = loaded(module).digest(DigestAlgorithm::Sha256);
    let mut grant = json!({
        "_type": "AUTOMATION_GRANT",
        "uid": {"_type": "HIER_OBJECT_ID", "value": "8f2c1d3e-4b5a-4c6d-9e7f-0a1b2c3d4e5f"},
        "module": module["id"],
        "module_digest": {"_type": "CONTENT_DIGEST", "algorithm": digest.algorithm, "value": digest.value},
        "template_digests": [{"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": template_digest()}],
        "outputs": ["cha2ds2_vasc"],
        "approver": "approver-1",
        "approved": {"_type": "Iso8601_date_time", "value": "2026-12-01T09:00:00Z"},
        "reason": "validated locally",
        "art22_ground": "law",
        "art9_ground": "substantial_public_interest",
        "measures_reference": "measures-1",
        "impact_assessment_reference": "dpia-1"
    });
    change(&mut grant);
    grant
}

/// Runs the one case of `module` with `grant` added, expecting `expected`
/// unattended, and returns its failures.
async fn failures(
    case: impl FnOnce(&mut Value),
    grant_change: Option<fn(&mut Value)>,
    expected: &[&str],
) -> Vec<String> {
    let mut module = module(case);
    let first = &mut module["test_suites"][0]["cases"][0];
    if !expected.is_empty() {
        first["expected_unattended"] = json!(expected);
    }
    if let Some(change) = grant_change {
        let granted = grant(&module, change);
        module["test_suites"][0]["cases"][0]["grant"] = granted;
    }
    let reports = suite::run(&loaded(&module), &engine()).await;
    reports[0].failures.clone()
}

fn none(_: &mut Value) {}

#[tokio::test]
async fn an_allowed_act_passes_when_expected_and_fails_when_not() {
    assert_eq!(
        Vec::<String>::new(),
        failures(none, Some(none), &["cha2ds2_vasc"]).await
    );
    assert_eq!(
        vec![r#"unattended ["cha2ds2_vasc"], expected []"#.to_owned()],
        failures(none, Some(none), &[]).await
    );
}

/// Asserts that the case acts on nothing: it passes expecting none and
/// fails expecting the output.
async fn refused(case: fn(&mut Value), grant_change: Option<fn(&mut Value)>) {
    assert_eq!(
        Vec::<String>::new(),
        failures(case, grant_change, &[]).await
    );
    assert_eq!(
        vec![r#"unattended [], expected ["cha2ds2_vasc"]"#.to_owned()],
        failures(case, grant_change, &["cha2ds2_vasc"]).await
    );
}

#[tokio::test]
async fn a_ceiling_a_proposal_deployment_acts_on_nothing() {
    refused(
        |case| case["deployment_ceiling"] = json!("proposal"),
        Some(none),
    )
    .await;
}

#[tokio::test]
async fn a_no_grant_acts_on_nothing() {
    refused(none, None).await;
    refused(none, Some(|g| g["outputs"] = json!(["other"]))).await;
}

#[tokio::test]
async fn a_grant_binding_acts_on_nothing() {
    refused(
        none,
        Some(|g| g["module_digest"]["value"] = json!("cc".repeat(32))),
    )
    .await;
    refused(
        none,
        Some(|g| {
            g.as_object_mut()
                .expect("a grant")
                .remove("template_digests");
        }),
    )
    .await;
}

#[tokio::test]
async fn a_grant_withdrawn_acts_on_nothing() {
    refused(
        none,
        Some(|g| {
            g["withdrawn"] = json!({"_type": "Iso8601_date_time", "value": "2026-12-05T09:00:00Z"});
        }),
    )
    .await;
}

#[tokio::test]
async fn a_grant_basis_acts_on_nothing() {
    refused(
        none,
        Some(|g| g["approver"] = json!("Example Clinical Content Team")),
    )
    .await;
    refused(none, Some(|g| g["measures_reference"] = json!(""))).await;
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
        Some(none),
    )
    .await;
}

// NOTE: CDS draft master03: a module may not ceil an output of another class at
// `unattended_derived`, so A-KIND is reached under a `proposal` ceiling, before A-CEILING.
#[tokio::test]
async fn a_kind_an_action_class_other_than_score_acts_on_nothing() {
    let mut module = module(none);
    module["outputs"][0]["action_class"] = json!("observation_note");
    module["intended_use"]["automation_ceiling"] = json!("proposal");
    module["test_suites"][0]["cases"][0]["deployment_ceiling"] = json!("proposal");
    let granted = grant(&module, none);
    module["test_suites"][0]["cases"][0]["grant"] = granted;
    let reports = suite::run(&loaded(&module), &engine()).await;
    assert_eq!(Vec::<String>::new(), reports[0].failures);
}
