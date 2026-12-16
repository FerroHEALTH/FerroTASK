// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definition rules D1 to D5 (PROC 2.0.0 draft, Conformance,
//! "Definition rules (D, L)"): each edit of the worked example breaks one
//! rule, and the loader names it with the JSON pointer of the member.

#![expect(
    clippy::disallowed_types,
    reason = "a test edits the worked example's canonical JSON member by member"
)]

use std::collections::BTreeSet;

use ferrotask_tp::library::Library;
use ferrotask_tp::refusal::Rule;
use openehr_cds::draft::cds_3_0::module::module_kind::ModuleKind;
use serde_json::{Value, json};

use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

use crate::support::{
    Modules, TRUST, assert_refused, at, example, refusals, validate, validate_in,
};

const SCREEN_TASK: &str = "/plans/0/body/members/0";
const CHOICE: &str = "/plans/0/body/members/1";
const BRANCH: &str = "/plans/0/body/members/1/branches/0";
const CULTURES: &str = "/plans/0/body/members/1/branches/0/body/members/0";
const ANTIBIOTIC: &str = "/plans/0/body/members/1/branches/0/body/members/1";
const RELATED: &str = "/plans/0/body/members/1/branches/0/body/members/1/start/related/0";

fn edited(edit: impl FnOnce(&mut Value)) -> Value {
    let mut document = example();
    edit(&mut document);
    document
}

fn invariants(document: &Value) -> Vec<(String, &'static str)> {
    refusals(document)
        .iter()
        .map(|r| (r.path.clone(), r.invariant().unwrap_or("")))
        .collect()
}

fn text(value: &str) -> Value {
    json!({"_type": "DV_TEXT", "value": value})
}

fn sub_plan(id: &str, node: &str, target: &str) -> Value {
    json!({
        "_type": "SUB_PLAN_TASK", "id": id, "archetype_node_id": node,
        "name": text(id), "required": true, "target_plan": target
    })
}

fn task_plan(id: &str, member: &Value) -> Value {
    json!({
        "_type": "TASK_PLAN", "id": id, "archetype_node_id": "id20", "name": text(id),
        "body": {
            "_type": "TASK_GROUP", "id": format!("{id}_body"), "archetype_node_id": "id21",
            "name": text(id), "required": true, "ordering": "sequential", "join": "all",
            "members": [member]
        }
    })
}

#[test]
fn the_worked_example_satisfies_every_definition_rule() {
    validate(&example()).expect("the worked example loads cleanly");
}

#[test]
fn d1_an_enumeration_value_outside_its_set_is_refused() {
    let document = edited(|d| d["subject_kind"] = "everyone".into());
    assert_refused(&document, Rule::D1, "/subject_kind", None);
}

#[test]
fn d1_two_items_with_one_id_are_refused() {
    let document = edited(|d| at(d, CHOICE)["id"] = "screen".into());
    assert_refused(
        &document,
        Rule::D1,
        &format!("{CHOICE}/id"),
        Some("Inv_ids_unique"),
    );
}

#[test]
fn d1_an_item_id_outside_its_pattern_is_refused() {
    let document = edited(|d| {
        at(d, CULTURES)["id"] = "1cultures".into();
        at(d, RELATED)["target_id"] = "1cultures".into();
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{CULTURES}/id"),
        Some("Inv_id_valid"),
    );
}

#[test]
fn d1_a_sequential_group_with_another_join_is_refused() {
    let document = edited(|d| at(d, "/plans/0/body")["join"] = "any".into());
    assert_refused(
        &document,
        Rule::D1,
        "/plans/0/body/join",
        Some("Inv_sequential_join"),
    );
}

#[test]
fn d1_a_count_join_without_its_count_is_refused() {
    let document = edited(|d| {
        at(d, "/plans/0/body")["ordering"] = "parallel".into();
        at(d, "/plans/0/body")["join"] = "count".into();
    });
    assert_refused(
        &document,
        Rule::D1,
        "/plans/0/body/join_count",
        Some("Inv_join_count"),
    );
}

#[test]
fn d1_a_single_default_branch_is_refused() {
    let document = edited(|d| {
        let branch = at(d, BRANCH);
        branch["is_default"] = true.into();
        branch.as_object_mut().unwrap().remove("condition");
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{CHOICE}/branches"),
        Some("Inv_branch_count"),
    );
}

#[test]
fn d1_a_condition_branch_without_its_condition_is_refused() {
    let document = edited(|d| {
        at(d, BRANCH).as_object_mut().unwrap().remove("condition");
    });
    assert_refused(&document, Rule::D1, BRANCH, Some("Inv_condition_kind"));
}

#[test]
fn d1_a_selector_on_a_condition_choice_is_refused() {
    let document = edited(|d| {
        at(d, CHOICE)["selector"] = json!({"_type": "CONTEXT_EXPRESSION", "expression": "sepsis_likely", "type": "Boolean"});
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{CHOICE}/selector"),
        Some("Inv_value_kind"),
    );
}

#[test]
fn d1_a_timeout_without_its_bound_is_refused() {
    let document = edited(|d| {
        at(d, &format!("{CULTURES}/timeout"))
            .as_object_mut()
            .unwrap()
            .remove("after");
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{CULTURES}/timeout"),
        Some("Inv_one_bound"),
    );
}

#[test]
fn d1_a_relation_to_the_item_itself_is_refused() {
    let document = edited(|d| at(d, RELATED)["target_id"] = "first_antibiotic".into());
    assert_refused(
        &document,
        Rule::D1,
        &format!("{RELATED}/target_id"),
        Some("Inv_not_self"),
    );
}

#[test]
fn d1_a_relation_to_no_item_is_refused() {
    let document = edited(|d| at(d, RELATED)["target_id"] = "nowhere".into());
    assert_refused(
        &document,
        Rule::D1,
        &format!("{RELATED}/target_id"),
        Some("Inv_relations_resolve"),
    );
}

#[test]
fn d1_a_negative_offset_is_refused() {
    let document = edited(|d| at(d, &format!("{RELATED}/offset_min"))["value"] = "-PT30M".into());
    assert_refused(
        &document,
        Rule::D1,
        RELATED,
        Some("Inv_offset_not_negative"),
    );
}

#[test]
fn d1_offsets_out_of_order_are_refused() {
    let document = edited(|d| at(d, &format!("{RELATED}/offset_min"))["value"] = "PT90M".into());
    assert_refused(&document, Rule::D1, RELATED, Some("Inv_offset_ordered"));
}

#[test]
fn d1_a_month_against_thirty_days_is_out_of_order_for_some_instant() {
    let document = edited(|d| {
        at(d, &format!("{RELATED}/offset_min"))["value"] = "P1M".into();
        at(d, &format!("{RELATED}/offset_max"))["value"] = "P30D".into();
    });
    assert_refused(&document, Rule::D1, RELATED, Some("Inv_offset_ordered"));
}

#[test]
fn d1_a_month_against_thirty_two_days_is_ordered_for_every_instant() {
    let document = edited(|d| {
        at(d, &format!("{RELATED}/offset_min"))["value"] = "P1M".into();
        at(d, &format!("{RELATED}/offset_max"))["value"] = "P32D".into();
    });
    validate(&document).expect("P1M <= P32D from every instant");
}

#[test]
fn d1_a_duration_that_is_no_iso_8601_duration_is_refused() {
    let document =
        edited(|d| at(d, &format!("{CULTURES}/timeout/after"))["value"] = "an hour".into());
    assert_refused(
        &document,
        Rule::D1,
        &format!("{CULTURES}/timeout/after"),
        Some("Valid_iso8601_duration"),
    );
}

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

#[test]
fn d1_a_decision_task_without_a_call_is_refused() {
    let document = edited(|d| {
        at(d, SCREEN_TASK).as_object_mut().unwrap().remove("call");
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{SCREEN_TASK}/call"),
        Some("Inv_call_resolved"),
    );
}

#[test]
fn d1_plans_that_link_in_a_cycle_are_refused() {
    let document = edited(|d| {
        let plans = d["plans"].as_array_mut().unwrap();
        plans[0]["body"]["members"]
            .as_array_mut()
            .unwrap()
            .push(sub_plan("follow", "id30", "followup"));
        plans.push(task_plan(
            "followup",
            &sub_plan("back", "id31", "screening"),
        ));
    });
    let found = invariants(&document);
    assert_eq!(
        found,
        vec![
            (String::new(), "Inv_top_level_exists"),
            ("/plans/0".to_owned(), "Inv_no_link_cycle"),
            ("/plans/1".to_owned(), "Inv_no_link_cycle"),
        ],
        "every plan of the cycle, and no top-level plan"
    );
}

#[test]
fn d1_a_link_to_no_plan_is_refused() {
    let document = edited(|d| {
        d["plans"][0]["body"]["members"]
            .as_array_mut()
            .unwrap()
            .push(sub_plan("follow", "id30", "nowhere"));
    });
    assert_refused(
        &document,
        Rule::D1,
        "/plans/0/body/members/2/target_plan",
        Some("Inv_targets_resolve"),
    );
}

#[test]
fn d1_a_group_subject_without_a_patient_focus_is_refused() {
    let document = edited(|d| d["subject_kind"] = "group".into());
    let found = invariants(&document);
    assert_eq!(
        found,
        vec![
            (format!("{BRANCH}/condition"), "Inv_group_reads_per_patient"),
            (CULTURES.to_owned(), "Inv_group_commits_per_patient"),
            (ANTIBIOTIC.to_owned(), "Inv_group_commits_per_patient"),
        ],
        "the patient read and the two committing tasks"
    );
}

#[test]
fn d1_an_item_event_on_the_planned_state_is_refused() {
    let document = edited(|d| {
        at(d, &format!("{ANTIBIOTIC}/start"))["events"] = json!([{
            "_type": "ITEM_EVENT", "item_id": "blood_cultures", "states": ["planned"]
        }]);
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{ANTIBIOTIC}/start/events/0/states"),
        Some("Inv_states_entered"),
    );
}

#[test]
fn d1_an_item_event_on_another_plan_is_refused() {
    let document = edited(|d| {
        at(d, &format!("{ANTIBIOTIC}/start"))["events"] = json!([{
            "_type": "ITEM_EVENT", "item_id": "first_antibiotic", "states": ["completed"]
        }]);
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{ANTIBIOTIC}/start/events/0/item_id"),
        Some("Inv_item_events_resolve"),
    );
}

#[test]
fn d1_a_sequential_repeat_over_instances_is_refused() {
    let document = edited(|d| {
        at(d, CULTURES)["repeat"] = json!({
            "_type": "REPEAT_SPEC", "parallel": false, "instance_is_focus": false,
            "instances": {"_type": "CONTEXT_EXPRESSION", "expression": "sepsis_likely", "type": "Boolean"}
        });
    });
    assert_refused(
        &document,
        Rule::D1,
        &format!("{CULTURES}/repeat/instances"),
        Some("Inv_instances_parallel"),
    );
}

#[test]
fn d2_an_identifier_without_a_namespace_is_refused() {
    let document = edited(|d| {
        d["definition_id"]["value"] = "openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0".into();
    });
    assert_refused(&document, Rule::D2, "/definition_id/value", None);
}

#[test]
fn d2_an_identifier_of_another_class_is_refused() {
    let document = edited(|d| {
        d["definition_id"]["value"] =
            "org.example.hospital::openEHR-PROC-TASK_DEFINITION.sepsis_screening.v1.0.0-rc.1"
                .into();
    });
    assert_refused(&document, Rule::D2, "/definition_id/value", None);
}

#[test]
fn d3_a_published_definition_naming_a_modified_module_is_refused() {
    let modified = "org.example::sepsis_screen.v1.3.0-rc.1";
    let mut document =
        edited(|d| at(d, &format!("{SCREEN_TASK}/call/module"))["value"] = modified.into());
    crate::support::publish(&mut document).expect("publishes");
    let mut modules = Modules::example();
    modules.add(modified, ModuleKind::Decision);
    let Err(ferrotask_tp::library::LoadError::Refused(found)) =
        validate_in(&Library::default(), &TRUST, &modules, &document)
    else {
        panic!("refused");
    };
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule(), Rule::D3, "{}", found[0]);
    assert_eq!(found[0].path, format!("{SCREEN_TASK}/call/module"));
}

#[test]
fn d3_a_module_reference_of_reduced_precision_is_refused() {
    let document = edited(|d| {
        at(d, &format!("{SCREEN_TASK}/call/module"))["value"] =
            "org.example::sepsis_screen.v1".into();
    });
    assert_refused(
        &document,
        Rule::D3,
        &format!("{SCREEN_TASK}/call/module/value"),
        None,
    );
}

#[test]
fn d4_a_condition_of_type_integer_is_refused() {
    let document = edited(|d| at(d, &format!("{BRANCH}/condition"))["expression"] = "1 + 1".into());
    assert_refused(
        &document,
        Rule::D4,
        &format!("{BRANCH}/condition/expression"),
        None,
    );
}

#[test]
fn d4_an_unknown_variable_is_refused() {
    let document =
        edited(|d| at(d, &format!("{BRANCH}/condition"))["expression"] = "septic_shock".into());
    assert_refused(
        &document,
        Rule::D4,
        &format!("{BRANCH}/condition/expression"),
        None,
    );
}

#[test]
fn d4_an_assignment_is_refused() {
    let document = edited(|d| {
        at(d, &format!("{BRANCH}/condition"))["expression"] = "sepsis_likely := True".into();
    });
    assert_refused(
        &document,
        Rule::D4,
        &format!("{BRANCH}/condition/expression"),
        None,
    );
}

#[test]
fn d5_a_module_that_is_not_loaded_is_refused() {
    let document = example();
    let Err(ferrotask_tp::library::LoadError::Refused(found)) =
        validate_in(&Library::default(), &TRUST, &Modules::default(), &document)
    else {
        panic!("refused");
    };
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule(), Rule::D5, "{}", found[0]);
    assert_eq!(found[0].path, format!("{SCREEN_TASK}/call/module"));
}

#[test]
fn d5_a_hand_off_to_a_work_plan_that_is_not_loaded_is_refused() {
    let document = edited(|d| {
        d["plans"][0]["body"]["members"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "_type": "HAND_OFF_TASK", "id": "transfer", "archetype_node_id": "id40",
                "name": text("transfer"), "required": true, "blocking": false,
                "target_definition": {
                    "_type": "DEFINITION_ID",
                    "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.icu_admission.v1.0.0"
                }
            }));
    });
    assert_refused(
        &document,
        Rule::D5,
        "/plans/0/body/members/2/target_definition/value",
        None,
    );
}

#[test]
fn d5_a_hand_off_naming_a_task_definition_is_refused() {
    let document = edited(|d| {
        d["plans"][0]["body"]["members"].as_array_mut().unwrap().push(json!({
            "_type": "HAND_OFF_TASK", "id": "transfer", "archetype_node_id": "id40",
            "name": text("transfer"), "required": true, "blocking": false,
            "target_definition": {
                "_type": "DEFINITION_ID",
                "value": "org.example.hospital::openEHR-PROC-TASK_DEFINITION.icu_admission.v1.0.0"
            }
        }));
    });
    assert_refused(
        &document,
        Rule::D1,
        "/plans/0/body/members/2/target_definition",
        Some("Inv_definition_target_class"),
    );
}

#[test]
fn d1_a_day_against_twenty_four_hours_is_out_of_order_across_a_daylight_saving_change() {
    let document = edited(|d| {
        at(d, &format!("{RELATED}/offset_min"))["value"] = "P1D".into();
        at(d, &format!("{RELATED}/offset_max"))["value"] = "PT24H".into();
    });
    assert_refused(&document, Rule::D1, RELATED, Some("Inv_offset_ordered"));
}

#[test]
fn d1_a_day_against_twenty_six_hours_is_ordered_for_every_instant() {
    let document = edited(|d| {
        at(d, &format!("{RELATED}/offset_min"))["value"] = "P1D".into();
        at(d, &format!("{RELATED}/offset_max"))["value"] = "PT26H".into();
    });
    validate(&document).expect("P1D <= PT26H from every instant");
}

#[test]
fn d1_a_branch_id_outside_its_pattern_is_refused() {
    let document = edited(|d| at(d, BRANCH)["id"] = "likely branch".into());
    assert_refused(
        &document,
        Rule::D1,
        &format!("{BRANCH}/id"),
        Some("Inv_id_valid"),
    );
}

#[test]
fn d9_an_authentication_whose_digest_is_not_the_canonical_forms_is_refused() {
    let mut document = crate::support::published();
    document["name"]["value"] = "Sepsis screening, changed after its approval".into();
    let changed = ferrotask_tp::canonical::artefact_bytes(&document).unwrap();
    document["authentication"]["signatures"][0]["value"] =
        crate::support::SIGNER.jws(&changed).unwrap().into();
    assert_refused(&document, Rule::D9, "/authentication/digest", None);
}

#[test]
fn d9_an_execution_needs_an_approval_of_the_published_digest() {
    use ferrotask_tp::canonical::{artefact_bytes, authentication_bytes};
    use ferrotask_tp::rules::authentication::approved;
    let document = crate::support::published();
    let canonical = artefact_bytes(&document).unwrap();
    let authentication = authentication_bytes(&document).unwrap();
    assert!(approved(
        Some("published"),
        &canonical,
        authentication.as_deref()
    ));
    assert!(
        !approved(Some("published"), &canonical, None),
        "no authentication"
    );
    let mut other = document.clone();
    other["authentication"]["approvals"][0]["digest"]["value"] = "00".into();
    let other = authentication_bytes(&other).unwrap();
    assert!(
        !approved(Some("published"), &canonical, other.as_deref()),
        "an approval of another digest"
    );
    assert!(
        approved(Some("release_candidate"), &canonical, None),
        "a candidate needs none"
    );
}
