// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The D1 and D10 cases on a definition's data: decision calls and the
//! variables they read and write, mappings, performers, starts, identifiers
//! and exits on patient data (PROC 2.0.0 draft, "Definition rules (D, L)").

use super::{ANTIBIOTIC, CULTURES, SCREEN_TASK, edited, invariants};
use crate::support::{assert_refused, at, validate};
use ferrotask_tp::refusal::Rule;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde_json::json;
use std::collections::BTreeSet;

#[test]
fn a_decision_call_names_no_operation_and_one_that_states_one_does_not_read() {
    // NOTE: PROC 2.0.0 draft, DECISION_CALL: a CALL of its own with no service and no operation.
    let document = edited(|d| at(d, &format!("{SCREEN_TASK}/call"))["operation"] = "run".into());
    let error =
        ferrotask_tp::read::read(&serde_json::to_vec(&document).unwrap()).expect_err("refused");
    assert!(
        matches!(error.kind(), ferrotask_tp::read::ReadErrorKind::Model(_)),
        "{error}"
    );
    assert_eq!(error.pointer(), format!("{SCREEN_TASK}/call/operation"));
}

#[test]
fn a_variable_a_decision_call_writes_is_derived_patient_derived() {
    let ProcDefinition::WorkPlan(plan) = ferrotask_tp::read::read(crate::support::EXAMPLE).unwrap()
    else {
        panic!("the worked example is a WORK_PLAN");
    };
    let derived = ferrotask_tp::derived::patient_derived(&plan, &|_| BTreeSet::new());
    // NOTE: PROC 2.0.0 draft, "Patient-derived variables": a variable any DECISION_CALL.output_map writes is patient-derived.
    assert!(derived.contains("sepsis_likely"), "{derived:?}");
    assert!(!derived.contains("screen_result"), "{derived:?}");
}

#[test]
fn a_variable_with_data_requirements_is_patient_derived_whatever_it_declares() {
    let variable: ContextVariable = serde_json::from_value(serde_json::json!({
        "_type": "EXTERNAL_VARIABLE",
        "name": "lactate",
        "type": "DV_QUANTITY",
        "patient_derived": false,
        "populating_call": {"_type": "QUERY_CALL",
            "query_name": "org.example::latest_lactate", "query_version": "1.0.0"},
        "output": "lactate",
        "refresh": "on_change",
        "data_requirements": [{"_type": "DATA_REQUIREMENT", "name": "diagnoses",
            "archetype_id": "openEHR-EHR-EVALUATION.problem_diagnosis.v1",
            "elements": [{"_type": "ELEMENT_BINDING", "name": "diagnosis",
                "path": "/data[at0001]/items[at0002]/value", "rm_type": "DV_CODED_TEXT"}],
            "cardinality": "many"}]
    }))
    .unwrap();
    // NOTE: PROC 2.0.0 draft, "Plan data context": a variable is never made less patient-derived than the derivation gives.
    assert!(ferrotask_tp::derived::declared(&variable));
}

#[test]
fn d1_an_output_bound_to_no_writable_variable_is_refused() {
    let document = edited(|d| {
        at(d, &format!("{SCREEN_TASK}/call/output_map/0"))["variable"] = "nowhere".into();
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{SCREEN_TASK}/call/output_map/0/variable"),
        Some("Inv_outputs_are_variables"),
    );
}

#[test]
fn d1_a_mapping_with_both_sides_is_refused() {
    let document = edited(|d| {
        at(d, &format!("{SCREEN_TASK}/call/output_map/0"))["expression"] = json!({"_type": "CONTEXT_EXPRESSION", "expression": "sepsis_likely", "type": "Boolean"});
    });
    let found = invariants(&document);
    let mapping = format!("{SCREEN_TASK}/call/output_map/0");
    assert!(
        found.contains(&(mapping.clone(), "Inv_one_side")),
        "{found:?}"
    );
    assert!(
        found.contains(&(format!("{mapping}/expression"), "Inv_outputs_are_variables")),
        "{found:?}"
    );
}

#[test]
fn d1_an_empty_performer_is_refused() {
    let document = edited(|d| at(d, "/plans/0")["performer"] = json!({"_type": "PERFORMER_SPEC"}));
    assert_refused(
        &document,
        Rule::D1,
        "/plans/0/performer",
        Some("Inv_not_empty"),
    );
}

#[test]
fn d1_an_empty_start_is_refused() {
    let document = edited(|d| {
        at(d, &format!("{ANTIBIOTIC}/start"))
            .as_object_mut()
            .unwrap()
            .remove("related");
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{ANTIBIOTIC}/start"),
        Some("Inv_not_empty"),
    );
}

#[test]
fn d1_an_identifier_that_disagrees_with_its_state_is_refused() {
    let document = edited(|d| d["description"]["lifecycle_state"] = "development".into());
    assert_refused(
        &document,
        Rule::D1,
        "/definition_id",
        Some("Inv_identifier_matches_state"),
    );
}

#[test]
fn d1_two_variables_with_one_name_are_refused() {
    let document = edited(|d| {
        at(d, "/context")
            .as_array_mut()
            .expect("a context")
            .push(json!({
                "_type": "LOCAL_VARIABLE",
                "name": "sepsis_likely",
                "type": "Boolean",
                "patient_derived": true
            }));
    });
    assert_refused(
        &document,
        Rule::D1,
        "/context/2",
        Some("Inv_variable_names_unique"),
    );
}

#[test]
fn d1_a_task_exit_that_completes_is_refused() {
    let document = edited(|d| {
        at(d, CULTURES)["exit"] = json!({
            "_type": "EXIT_SPEC",
            "condition": {"_type": "CONTEXT_EXPRESSION", "expression": "sepsis_likely", "type": "Boolean"},
            "interrupting": false, "outcome": "completed", "confirmation": "required"
        });
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{CULTURES}/exit"),
        Some("Inv_no_completed_exit"),
    );
}

// NOTE: PROC 2.0.0 draft, Engine moves, confirmation and the never-list, rule D10: a move derived from patient data always waits for a person.
#[test]
fn d10_an_unconfirmed_exit_on_patient_data_is_refused() {
    let document = edited(|d| {
        at(d, CULTURES)["exit"] = json!({
            "_type": "EXIT_SPEC",
            "condition": {"_type": "CONTEXT_EXPRESSION", "expression": "sepsis_likely", "type": "Boolean"},
            "interrupting": false, "outcome": "cancelled", "confirmation": "none"
        });
    });
    assert_refused(
        &document,
        Rule::D10,
        &format!("{CULTURES}/exit/confirmation"),
        None,
    );
}

// NOTE: PROC 2.0.0 draft, STATE_TRIGGER.confirmation: absent, the trigger takes the confirmation of the spec that holds it.
#[test]
fn d10_a_state_trigger_on_patient_data_under_an_unconfirmed_exit_is_refused() {
    let document = edited(|d| {
        at(d, CULTURES)["exit"] = json!({
            "_type": "EXIT_SPEC",
            "events": [{
                "_type": "STATE_TRIGGER",
                "condition": {"_type": "CONTEXT_EXPRESSION", "expression": "sepsis_likely", "type": "Boolean"},
                "edge": "becomes_true"
            }],
            "interrupting": false, "outcome": "cancelled", "confirmation": "none"
        });
    });
    assert_refused(
        &document,
        Rule::D10,
        &format!("{CULTURES}/exit/events/0/confirmation"),
        None,
    );
}

#[test]
fn d10_an_unconfirmed_exit_on_workflow_facts_loads() {
    let document = edited(|d| {
        at(d, CULTURES)["exit"] = json!({
            "_type": "EXIT_SPEC",
            "events": [{"_type": "DURATION_EVENT", "duration": {"_type": "Iso8601_duration", "value": "PT2H"}}],
            "interrupting": false, "outcome": "cancelled", "confirmation": "none"
        });
    });
    validate(&document).unwrap();
}
