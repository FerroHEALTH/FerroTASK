// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The governance profile's `DEPLOYMENT`: its members by the kind of
//! definition, its retention key, its closed member set and the parameter
//! values a work plan's deployment states.

use ferrotask_engine::governance::{Deployment, ParameterRefusal};
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_cds::draft::cds_3_0::result::named_value::NamedValue;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use serde_json::json;

fn code(terminology: &str, code: &str) -> TerminologyCode {
    TerminologyCode {
        terminology_id: terminology.to_owned(),
        terminology_version: None,
        code_string: code.to_owned(),
        uri: None,
    }
}

#[test]
fn one_code_in_two_terminologies_keys_two_categories() {
    let local = Deployment::new("org.example::plan.v1.0.0", code("local", "lab"));
    let national = Deployment::new(
        "org.example::plan.v1.0.0",
        code("http://example.org/cs", "lab"),
    );
    assert_eq!("local|lab", local.category());
    assert_ne!(local.category(), national.category());
}

#[test]
fn a_module_only_member_is_named_for_a_work_plan() {
    let mut deployment = Deployment::new("org.example::plan.v1.0.0", code("local", "lab"));
    assert_eq!(Vec::<&str>::new(), deployment.module_members());
    deployment.language = Some("nl".to_owned());
    assert_eq!(vec!["/language"], deployment.module_members());
}

#[test]
fn a_member_the_profile_does_not_declare_is_refused() {
    let read = serde_json::from_str::<Deployment>(
        r#"{"_type": "DEPLOYMENT", "definition": "org.example::plan.v1.0.0",
            "data_category": {"terminology_id": "local", "code_string": "lab"},
            "confirming_role": "nurse"}"#,
    );
    assert!(read.is_err(), "{read:?}");
}

/// A work plan declaring the `Integer` parameter `target_volume` and the
/// variable `lactate`, which is no parameter.
#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn plan() -> WorkPlan {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": "org.example.ward::openEHR-PROC-WORK_PLAN.fluids.v1.0.0"
        },
        "name": {"_type": "DV_TEXT", "value": "Fluids"},
        "archetype_node_id": "id1",
        "original_language": {
            "_type": "Terminology_code",
            "terminology_id": "ISO_639-1",
            "code_string": "en"
        },
        "context": [
            {
                "_type": "PARAMETER_VARIABLE",
                "name": "target_volume",
                "type": "Integer",
                "patient_derived": false,
                "is_mandatory": true
            },
            {
                "_type": "LOCAL_VARIABLE",
                "name": "lactate",
                "type": "Integer",
                "patient_derived": false
            }
        ],
        "plans": [{
            "_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {
                "_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id3",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "parallel", "join": "all",
                "members": [{"_type": "PERFORMABLE_TASK", "id": "dose", "archetype_node_id": "id9",
                    "name": {"_type": "DV_TEXT", "value": "dose"}, "required": true}]
            }
        }]
    }))
    .unwrap()
}

/// A deployment of [`plan`] stating `parameters`.
#[expect(
    clippy::disallowed_types,
    reason = "a NAMED_VALUE holds its value as JSON"
)]
fn stating(parameters: &[(&str, serde_json::Value)]) -> Deployment {
    let mut deployment = Deployment::new(
        "org.example.ward::openEHR-PROC-WORK_PLAN.fluids.v1.0.0",
        code("local", "lab"),
    );
    deployment.parameters = parameters
        .iter()
        .map(|(name, value)| NamedValue {
            name: (*name).to_owned(),
            value: value.clone(),
        })
        .collect();
    deployment
}

// NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-PARAMETER refuses a parameter that is missing, unknown or ill-typed.
#[test]
fn a_value_of_a_declared_parameter_and_its_type_is_admitted() {
    assert_eq!(
        Ok(()),
        stating(&[("target_volume", json!(500))]).check_parameters(&plan())
    );
    assert_eq!(Ok(()), stating(&[]).check_parameters(&plan()));
}

#[test]
fn a_parameter_the_plan_does_not_declare_is_refused() {
    assert_eq!(
        Err(ParameterRefusal::Undeclared("flow".to_owned())),
        stating(&[("flow", json!(5))]).check_parameters(&plan())
    );
}

#[test]
fn a_context_variable_that_is_no_parameter_is_refused() {
    assert_eq!(
        Err(ParameterRefusal::Undeclared("lactate".to_owned())),
        stating(&[("lactate", json!(2))]).check_parameters(&plan())
    );
}

#[test]
fn a_value_of_another_type_is_refused() {
    assert_eq!(
        Err(ParameterRefusal::IllTyped("target_volume".to_owned())),
        stating(&[("target_volume", json!("VALUE-NOT-AN-INTEGER"))]).check_parameters(&plan())
    );
}

#[test]
fn a_parameter_stated_with_no_value_is_refused() {
    assert_eq!(
        Err(ParameterRefusal::Missing("target_volume".to_owned())),
        stating(&[("target_volume", json!(null))]).check_parameters(&plan())
    );
}

#[test]
fn a_parameter_stated_twice_is_refused() {
    assert_eq!(
        Err(ParameterRefusal::Twice("target_volume".to_owned())),
        stating(&[("target_volume", json!(1)), ("target_volume", json!(2))])
            .check_parameters(&plan())
    );
}

#[test]
fn a_refusal_names_the_parameter_and_never_its_value() {
    let refused = stating(&[("target_volume", json!("VALUE-SECRET"))])
        .check_parameters(&plan())
        .unwrap_err();
    assert!(!refused.to_string().contains("VALUE-SECRET"), "{refused}");
    assert!(
        !format!("{refused:?}").contains("VALUE-SECRET"),
        "{refused:?}"
    );
}
