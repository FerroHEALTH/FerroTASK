// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The watches a reached item arms (PROC 2.0.0 draft, "Data requirements
//! and change detection": one per requirement of each watched variable a
//! waiting condition of the item reads).

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::change::arming::{Arming, arming, conditions};
use ferrotask_engine::phase::plan_item;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use serde_json::{Value, json};

fn external(name: &str, archetype: &str, refresh: &str) -> Value {
    json!({
        "_type": "EXTERNAL_VARIABLE", "name": name, "type": "Real", "patient_derived": true,
        "output": "value", "refresh": refresh,
        "populating_call": {"_type": "QUERY_CALL", "query_name": format!("org.example::{name}"),
            "query_version": "1.0.0"},
        "data_requirements": [{"_type": "DATA_REQUIREMENT", "name": name,
            "archetype_id": archetype, "template_id": "vitals.v1",
            "elements": [{"_type": "ELEMENT_BINDING", "name": "v",
                "path": "/data[id2]/events[id3]/data[id4]/items[id5]/value", "rm_type": "DV_QUANTITY"}],
            "cardinality": "many"}]
    })
}

fn task(id: &str, precondition: Option<&str>) -> Value {
    let mut task = json!({"_type": "PERFORMABLE_TASK", "id": id, "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": id}, "required": true});
    if let Some(expression) = precondition {
        task["start"] = json!({"_type": "START_SPEC", "override": "prohibited",
            "confirmation": "required", "preconditions": [{"_type": "BOOLEAN_CONTEXT_EXPRESSION",
                "expression": expression, "type": "Boolean"}]});
    }
    task
}

fn plan() -> WorkPlan {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.fluids.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Fluids"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1",
            "code_string": "en"},
        "subject_kind": "individual",
        "context": [
            external("lactate", "openEHR-EHR-OBSERVATION.lactate.v1", "on_change"),
            external("weight", "openEHR-EHR-OBSERVATION.body_weight.v2", "on_change"),
            external("sodium", "openEHR-EHR-OBSERVATION.sodium.v1", "on_use"),
        ],
        "plans": [{"_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {"_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "parallel", "join": "all", "members": [
                    task("dose", Some("$lactate > 2.0 and $sodium < 150.0")),
                    task("plain", None),
                ]}}]
    }))
    .unwrap()
}

fn armings(item: &str) -> Vec<Arming> {
    let plan = plan();
    let item = plan_item(&plan, item).unwrap();
    arming(&plan, &conditions(item)).unwrap()
}

#[test]
fn a_waiting_precondition_arms_the_watched_variables_it_reads() {
    assert_eq!(
        vec![Arming {
            variable: "lactate".to_owned(),
            archetype_id: "openEHR-EHR-OBSERVATION.lactate.v1".to_owned(),
            template_id: Some("vitals.v1".to_owned()),
        }],
        armings("dose"),
        "lactate is read and on_change; weight is not read; sodium is read on use"
    );
}

#[test]
fn an_item_with_no_waiting_condition_arms_nothing() {
    assert_eq!(Vec::<Arming>::new(), armings("plain"));
}
