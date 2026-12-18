// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definition rules D1 to D5 (PROC 2.0.0 draft, Conformance,
//! "Definition rules (D, L)"): each edit of the worked example breaks one
//! rule, and the loader names it with the JSON pointer of the member.

#![expect(
    clippy::disallowed_types,
    reason = "a test edits the worked example's canonical JSON member by member"
)]

use ferrotask_tp::library::Library;
use ferrotask_tp::refusal::Rule;
use openehr_cds::draft::cds_3_0::module::module_kind::ModuleKind;
use serde_json::{Value, json};

use crate::support::{
    Modules, TRUST, assert_refused, at, example, refusals, validate, validate_in,
};

mod data;
mod moves;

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
fn d4_a_priority_of_another_type_is_refused() {
    // NOTE: PROC 2.0.0 draft, TASK.priority: an expression of type `Terminology_code`, checked by D4.
    let document =
        edited(|d| at(d, &format!("{CULTURES}/priority"))["expression"] = "1 + 1".into());
    assert_refused(
        &document,
        Rule::D4,
        &format!("{CULTURES}/priority/expression"),
        None,
    );
}

#[test]
fn d4_a_priority_code_outside_the_task_priority_group_is_refused() {
    // NOTE: PROC 2.0.0 draft, "The expression profile": only the four `task priority` codes take the openEHR form.
    let document = edited(|d| {
        at(d, &format!("{CULTURES}/priority"))["expression"] = "[openehr::elective]".into();
    });
    assert_refused(
        &document,
        Rule::D4,
        &format!("{CULTURES}/priority/expression"),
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

#[test]
fn d9_each_state_but_published_needs_no_approval_to_execute() {
    use ferrotask_operator_api::lifecycle::LifecycleState;
    use ferrotask_tp::canonical::artefact_bytes;
    use ferrotask_tp::rules::authentication::approved;
    let canonical = artefact_bytes(&crate::support::published()).unwrap();
    for state in [
        LifecycleState::Development,
        LifecycleState::ReleaseCandidate,
        LifecycleState::Deprecated,
        LifecycleState::Rejected,
    ] {
        assert!(
            approved(Some(state.as_str()), &canonical, None),
            "{} needs no approval",
            state.as_str()
        );
    }
}

#[test]
fn d9_a_published_definition_executes_only_with_its_approval() {
    use ferrotask_operator_api::lifecycle::LifecycleState;
    use ferrotask_tp::canonical::{artefact_bytes, authentication_bytes};
    use ferrotask_tp::rules::authentication::approved;
    let document = crate::support::published();
    let canonical = artefact_bytes(&document).unwrap();
    let authentication = authentication_bytes(&document).unwrap();
    let published = Some(LifecycleState::Published.as_str());
    assert!(approved(published, &canonical, authentication.as_deref()));
    assert!(!approved(published, &canonical, None), "no authentication");
}

#[test]
fn d9_a_state_outside_the_five_is_not_approved() {
    use ferrotask_tp::canonical::{artefact_bytes, authentication_bytes};
    use ferrotask_tp::rules::authentication::approved;
    let document = crate::support::published();
    let canonical = artefact_bytes(&document).unwrap();
    let authentication = authentication_bytes(&document).unwrap();
    for spelling in ["retired", "Published", "draft", ""] {
        assert!(
            !approved(Some(spelling), &canonical, None),
            "{spelling:?} names no state, so no approval"
        );
        assert!(
            !approved(Some(spelling), &canonical, authentication.as_deref()),
            "{spelling:?} names no state, even with an approval of the digest"
        );
    }
}
