// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A `SYSTEM_CALL`'s `input_map` evaluated over the stored context values
//! (PROC 2.0.0 draft, `SYSTEM_CALL` and `PARAMETER_MAPPING`;
//! `docs/architecture.md` section 7.6).

#![expect(
    clippy::disallowed_types,
    reason = "a test writes the definition and the stored values as their canonical JSON"
)]

use ferrotask_engine::dispatch::arguments::{ArgumentError, evaluate};
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCallData;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use serde_json::{Value, json};

fn plan() -> WorkPlan {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.ward::openEHR-PROC-WORK_PLAN.porter.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Porter"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1",
            "code_string": "en"},
        "subject_kind": "individual",
        "context": [
            {"_type": "LOCAL_VARIABLE", "name": "ward", "type": "String", "patient_derived": false},
            {"_type": "LOCAL_VARIABLE", "name": "beds", "type": "Integer", "patient_derived": false},
            {"_type": "LOCAL_VARIABLE", "name": "note", "type": "String", "patient_derived": false}
        ],
        "plans": [{"_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {"_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "parallel", "join": "all",
                "members": [{"_type": "PERFORMABLE_TASK", "id": "move", "archetype_node_id": "id9",
                    "name": {"_type": "DV_TEXT", "value": "move"}, "required": true}]}}]
    }))
    .unwrap()
}

fn call(input_map: &Value) -> SystemCallData {
    let mut call = json!({
        "_type": "SYSTEM_CALL",
        "service": {"_type": "DV_URI", "value": "https://porters.example"},
        "operation": "move"
    });
    if !input_map.is_null() {
        call["input_map"] = input_map.clone();
    }
    serde_json::from_value(call).unwrap()
}

fn mapping(parameter: &str, expression: &str, ty: &str) -> Value {
    json!({"_type": "PARAMETER_MAPPING", "parameter": parameter,
        "expression": {"_type": "CONTEXT_EXPRESSION", "expression": expression, "type": ty}})
}

fn stored(variable: &str, value: &Value) -> ContextValue {
    serde_json::from_value(json!({
        "_type": "CONTEXT_VALUE",
        "work_plan_execution": {"_type": "HIER_OBJECT_ID",
            "value": "6f1c2d3e-0000-4000-8000-000000000001"},
        "variable": variable,
        "state": "present",
        "value": value,
        "as_of": {"_type": "Iso8601_date_time", "value": "2027-01-04T12:00:00Z"}
    }))
    .unwrap()
}

#[test]
fn each_input_is_its_expression_over_the_stored_values_and_an_absent_one_is_left_out() {
    let (ward, beds) = (stored("ward", &json!("4B")), stored("beds", &json!(12)));
    let arguments = evaluate(
        &plan(),
        &call(&json!([
            mapping("ward", "ward", "String"),
            mapping("free", "beds - 2", "Integer"),
            mapping("note", "note", "String")
        ])),
        &[&ward, &beds],
    )
    .unwrap();
    let written: Vec<(&str, &str)> = arguments
        .values()
        .iter()
        .map(|(name, value)| (name.as_str(), value.get()))
        .collect();
    assert_eq!(vec![("free", "10"), ("ward", "\"4B\"")], written);
    assert_eq!(
        "Arguments([\"free\", \"ward\"])",
        format!("{arguments:?}"),
        "the Debug rendering names no value"
    );
}

#[test]
fn a_call_without_an_input_map_sends_no_arguments() {
    let arguments = evaluate(&plan(), &call(&Value::Null), &[]).unwrap();
    assert!(arguments.values().is_empty());
}

#[test]
fn a_library_expression_or_one_that_does_not_compile_is_refused() {
    let library = json!([{"_type": "PARAMETER_MAPPING", "parameter": "ward",
        "expression": {"_type": "CONTEXT_EXPRESSION", "type": "String",
            "library_ref": {"_type": "MODULE_ID", "value": "org.example::ward.v1"}}}]);
    assert!(matches!(
        evaluate(&plan(), &call(&library), &[]),
        Err(ArgumentError::NotInline { parameter }) if parameter == "ward"
    ));
    assert!(matches!(
        evaluate(&plan(), &call(&json!([mapping("ward", "nowhere", "String")])), &[]),
        Err(ArgumentError::Expression { parameter, .. }) if parameter == "ward"
    ));
}
