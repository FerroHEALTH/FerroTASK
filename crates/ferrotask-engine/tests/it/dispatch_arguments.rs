// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A `SYSTEM_CALL`'s `input_map` evaluated over the stored context values,
//! and its reported outputs bound through its `output_map` (PROC 2.0.0
//! draft, `SYSTEM_CALL` and `PARAMETER_MAPPING`; `docs/architecture.md`
//! section 7.6).

#![expect(
    clippy::disallowed_types,
    reason = "a test writes the definition and the stored values as their canonical JSON"
)]

use ferrotask_engine::dispatch::Values;
use ferrotask_engine::dispatch::arguments::{ArgumentError, evaluate};
use ferrotask_engine::dispatch::outputs::{OutputError, bind};
use ferrotask_engine::history::{Attribution, Header};
use ferrotask_operator_api::settings::schema::Parameter;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::definition::parameter_mapping::ParameterMapping;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCall;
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

fn call(input_map: &Value) -> SystemCall {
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

/// The `input_map` of `call`.
fn mappings(call: &SystemCall) -> &[ParameterMapping] {
    call.input_map.as_deref().unwrap_or_default()
}

fn mapping(parameter: &str, expression: &str, ty: &str) -> Value {
    json!({"_type": "PARAMETER_MAPPING", "parameter": parameter,
        "expression": {"_type": "CONTEXT_EXPRESSION", "expression": expression, "type": ty}})
}

fn stored(variable: &str, value: &Value) -> ContextValue {
    serde_json::from_value(json!({
        "_type": "CONTEXT_VALUE",
        "uid": {"_type": "HIER_OBJECT_ID", "value": format!("6f1c2d3e-0000-4000-8000-000000000001::{}", variable)},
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
        mappings(&call(&json!([
            mapping("ward", "ward", "String"),
            mapping("free", "beds - 2", "Integer"),
            mapping("note", "note", "String")
        ]))),
        &[&ward, &beds],
    )
    .unwrap();
    let written: Vec<(&str, &str, String)> = arguments
        .parameters
        .iter()
        .map(|input| {
            (
                input.name.as_str(),
                input.r#type.as_str(),
                input.value.to_string(),
            )
        })
        .collect();
    assert_eq!(
        vec![
            ("ward", "String", "\"4B\"".to_owned()),
            ("free", "Integer", "10".to_owned())
        ],
        written
    );
    let rendered = format!("{arguments:?}");
    assert!(
        rendered.contains("[\"ward\", \"free\"]") && !rendered.contains("4B"),
        "the Debug rendering names no value: {rendered}"
    );
}

#[test]
fn a_call_without_an_input_map_sends_no_arguments() {
    let arguments = evaluate(&plan(), mappings(&call(&Value::Null)), &[]).unwrap();
    assert_eq!(Vec::<ParameterValue>::new(), arguments.parameters);
}

#[test]
fn a_library_expression_or_one_that_does_not_compile_is_refused() {
    let library = json!([{"_type": "PARAMETER_MAPPING", "parameter": "ward",
        "expression": {"_type": "CONTEXT_EXPRESSION", "type": "String",
            "library_ref": {"_type": "MODULE_ID", "value": "org.example::ward.v1"}}}]);
    assert!(matches!(
        evaluate(&plan(), mappings(&call(&library)), &[]),
        Err(ArgumentError::NotInline { parameter }) if parameter == "ward"
    ));
    assert!(matches!(
        evaluate(&plan(), mappings(&call(&json!([mapping("ward", "nowhere", "String")]))), &[]),
        Err(ArgumentError::Expression { parameter, .. }) if parameter == "ward"
    ));
}

/// A call whose `output_map` binds `code` to `note` and `count` to `beds`.
fn reporting() -> SystemCall {
    let mut call = call(&Value::Null);
    call.output_map = Some(
        serde_json::from_value(json!([
            {"_type": "PARAMETER_MAPPING", "parameter": "code", "variable": "note"},
            {"_type": "PARAMETER_MAPPING", "parameter": "count", "variable": "beds"}
        ]))
        .unwrap(),
    );
    call
}

fn declared() -> Vec<Parameter> {
    serde_json::from_value(json!([
        {"name": "code", "type": "String"}, {"name": "count", "type": "Integer"}
    ]))
    .unwrap()
}

fn bound(reported: &Value) -> Result<ferrotask_engine::dispatch::outputs::Bound, OutputError> {
    let reported: Values = serde_json::from_value(reported.clone()).unwrap();
    bind(
        &plan(),
        &reporting(),
        (&reported, &declared()),
        &HierObjectId::new("6f1c2d3e-0000-4000-8000-000000000001").unwrap(),
        &Header::new(
            &"2027-01-04T12:00:00+00:00[UTC]".parse().unwrap(),
            Attribution::system(),
        ),
    )
}

#[test]
fn a_reported_output_sets_its_variable_and_one_left_out_is_unknown() {
    let bound = bound(&json!({"code": "A1"})).unwrap();
    let states: Vec<(&str, &ValueState, Option<&Value>)> = bound
        .values
        .iter()
        .map(|value| {
            (
                value.variable.as_str(),
                &value.state,
                value.value.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        vec![
            ("note", &ValueState::Present, Some(&json!("A1"))),
            ("beds", &ValueState::Unknown, None)
        ],
        states
    );
    assert_eq!(2, bound.events.len(), "one context event per variable");
}

#[test]
fn an_undeclared_or_ill_typed_output_is_refused() {
    assert!(matches!(
        bound(&json!({"other": 1})),
        Err(OutputError::Undeclared { output }) if output == "other"
    ));
    assert!(matches!(
        bound(&json!({"count": "many"})),
        Err(OutputError::Value { output, .. }) if output == "count"
    ));
}

#[test]
fn a_temporal_input_is_written_as_its_iso8601_object() {
    // NOTE: PROC 2.0.0 draft, "Serialisation": an `Iso8601_*` value is an object of `_type` and `value`.
    let arguments = evaluate(
        &plan(),
        mappings(&call(&json!([
            mapping("wait", "PT15M", "Duration"),
            mapping("day", "2031-02-03", "Date")
        ]))),
        &[],
    )
    .unwrap();
    let written: Vec<(&str, Value)> = arguments
        .parameters
        .iter()
        .map(|input| (input.name.as_str(), input.value.clone()))
        .collect();
    assert_eq!(
        vec![
            (
                "wait",
                json!({"_type": "Iso8601_duration", "value": "PT15M"})
            ),
            (
                "day",
                json!({"_type": "Iso8601_date", "value": "2031-02-03"})
            )
        ],
        written
    );
}
