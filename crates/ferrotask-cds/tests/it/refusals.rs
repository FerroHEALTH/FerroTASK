// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One case per load refusal code of the CDS 3.0.0 draft (master13, Load
//! refusals; The conformance suite: "invalid modules, at least one per load
//! refusal code, each with the code and JSON pointer it is expected to be
//! refused with"), each a variant of the draft example. The import codes are in
//! `imports`, the signature in `signatures` and the deployment codes in
//! `deployment`.

#![expect(
    clippy::disallowed_types,
    reason = "the cases build module variants on their JSON form"
)]

use ferrotask_cds::refusal::LoadCode;
use serde_json::{Value, json};

use crate::fixture::{add_term, assert_refused, push, refusals, variant};

fn case(change: impl FnOnce(&mut Value), code: LoadCode, pointer: &str) {
    assert_refused(&variant(change), code, pointer);
}

/// Adds a typed input with its term text.
pub(crate) fn input(module: &mut Value, name: &str, ty: &str) {
    push(
        module,
        "inputs",
        json!({"_type": "INPUT_DEFINITION", "name": name, "type": ty, "min": 0}),
    );
    add_term(module, name);
}

/// Adds a definition with its term text.
pub(crate) fn definition(module: &mut Value, name: &str, ty: &str, expression: &str) {
    push(
        module,
        "definitions",
        json!({"_type": "DEFINITION", "name": name, "type": ty, "expression": expression}),
    );
    add_term(module, name);
}

/// Makes the module `published`, with every member publication needs except
/// its authentication.
pub(crate) fn published(module: &mut Value) {
    module["description"]["lifecycle_state"] = "published".into();
    module["id"]["value"] = "org.example::cha2ds2_vasc.v1.0.0".into();
}

// NOTE: CDS 3.0.0 draft master12, Booleans and integers, and master13, Load refusals: the pointer names the missing member.
#[test]
fn a_missing_mandatory_boolean_is_refused_at_its_own_pointer() {
    case(
        |m| {
            m["lifecycle"]
                .as_object_mut()
                .expect("object")
                .remove("experimental");
        },
        LoadCode::JsonShape,
        "/lifecycle/experimental",
    );
}

#[test]
fn an_unknown_null_or_empty_member_or_a_missing_type() {
    case(
        |m| m["lifecycle"]["foo"] = 1.into(),
        LoadCode::JsonMember,
        "/lifecycle/foo",
    );
    case(
        |m| m["functions"] = Value::Null,
        LoadCode::JsonMember,
        "/functions",
    );
    case(
        |m| m["functions"] = json!([]),
        LoadCode::JsonMember,
        "/functions",
    );
    case(
        |m| {
            m["lifecycle"]
                .as_object_mut()
                .expect("object")
                .remove("_type");
        },
        LoadCode::JsonMember,
        "/lifecycle/_type",
    );
    case(
        |m| m["lifecycle"]["_type"] = "INPUT_DEFINITION".into(),
        LoadCode::JsonMember,
        "/lifecycle/_type",
    );
}

#[test]
fn a_member_of_the_wrong_shape_or_an_unknown_literal() {
    case(
        |m| m["rm_release"] = 5.into(),
        LoadCode::JsonShape,
        "/rm_release",
    );
    case(
        |m| m["kind"] = "planner".into(),
        LoadCode::JsonShape,
        "/kind",
    );
    case(
        |m| {
            m.as_object_mut().expect("object").remove("rm_release");
        },
        LoadCode::JsonShape,
        "/rm_release",
    );
}

#[test]
fn a_language_version_the_engine_does_not_implement() {
    case(
        |m| m["language_version"] = "2.0.0".into(),
        LoadCode::LangVersion,
        "/language_version",
    );
}

#[test]
fn an_identifier_off_the_module_id_rule() {
    case(
        |m| m["id"]["value"] = "cha2ds2_vasc.v1.0.0".into(),
        LoadCode::IdGrammar,
        "/id/value",
    );
}

#[test]
fn a_version_modifier_that_does_not_fit_the_state() {
    case(
        |m| m["id"]["value"] = "org.example::cha2ds2_vasc.v1.0.0-beta.1".into(),
        LoadCode::IdState,
        "/id/value",
    );
}

#[test]
fn a_rejected_module() {
    case(
        |m| {
            m["description"]["lifecycle_state"] = "rejected".into();
        },
        LoadCode::LifecycleRejected,
        "/description/lifecycle_state",
    );
}

#[test]
fn a_lifecycle_state_outside_the_five() {
    case(
        |m| m["description"]["lifecycle_state"] = "draft".into(),
        LoadCode::LifecycleText,
        "/description/lifecycle_state",
    );
}

#[test]
fn a_published_module_without_authentication() {
    case(published, LoadCode::Published, "/authentication");
}

#[test]
fn a_digest_that_does_not_match() {
    case(
        |m| {
            m["authentication"] = json!({
                "_type": "ARTEFACT_AUTHENTICATION",
                "digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": "00"}
            });
        },
        LoadCode::Digest,
        "/authentication/digest",
    );
}

#[test]
fn a_name_off_the_name_rule_or_reserved() {
    case(
        |m| m["inputs"][0]["name"] = "Birth".into(),
        LoadCode::NameGrammar,
        "/inputs/0/name",
    );
    case(
        |m| input(m, "today", "Iso8601_date"),
        LoadCode::NameGrammar,
        "/inputs/2/name",
    );
}

#[test]
fn a_feature_name_used_twice() {
    case(
        |m| definition(m, "sex", "Boolean", "True"),
        LoadCode::NameDuplicate,
        "/definitions/8/name",
    );
}

#[test]
fn a_calculator_with_rule_sets() {
    case(|m| m["kind"] = "calculator".into(), LoadCode::Kind, "/kind");
}

#[test]
fn a_manifest_of_another_rm_release() {
    case(
        |m| m["dependencies"]["rm_release"] = "1.1.0".into(),
        LoadCode::Manifest,
        "/dependencies/rm_release",
    );
}

#[test]
fn a_named_artefact_without_a_pin() {
    case(
        |m| {
            m["dependencies"]["artefacts"]
                .as_array_mut()
                .expect("pins")
                .remove(1);
        },
        LoadCode::Manifest,
        "/outputs/0/target_template_id",
    );
}

#[test]
fn an_expression_that_does_not_parse() {
    case(
        |m| m["rule_sets"][0]["rules"][0]["condition"] = "cha2ds2_vasc >=".into(),
        LoadCode::ExprParse,
        "/rule_sets/0/rules/0/condition",
    );
}

#[test]
fn a_construct_the_profile_refuses() {
    case(
        |m| definition(m, "seen", "Boolean", "there_exists diagnoses"),
        LoadCode::ExprProfile,
        "/definitions/8/expression",
    );
}

#[test]
fn a_name_that_resolves_to_nothing() {
    case(
        |m| m["rule_sets"][0]["rules"][0]["condition"] = "missing_score >= 2".into(),
        LoadCode::ExprName,
        "/rule_sets/0/rules/0/condition",
    );
}

#[test]
fn an_expression_of_the_wrong_type() {
    case(
        |m| m["definitions"][7]["type"] = "Integer".into(),
        LoadCode::ExprType,
        "/definitions/7/expression",
    );
    case(
        |m| m["applicability"][0] = "age".into(),
        LoadCode::ExprType,
        "/applicability/0",
    );
}

#[test]
fn definitions_that_read_each_other() {
    case(
        |m| {
            definition(m, "loop_a", "Boolean", "loop_b");
            definition(m, "loop_b", "Boolean", "loop_a");
        },
        LoadCode::ExprCycle,
        "/definitions/8/expression",
    );
}

#[test]
fn a_point_moved_by_an_operator() {
    case(
        |m| {
            input(m, "onset", "Iso8601_date_time");
            definition(m, "later", "Iso8601_date_time", "onset + PT1H");
        },
        LoadCode::ExprTemporal,
        "/definitions/8/expression",
    );
}

#[test]
fn the_product_of_two_quantities() {
    case(
        |m| {
            input(m, "lactate", "DV_QUANTITY");
            definition(m, "squared", "Any", "lactate * lactate");
        },
        LoadCode::ExprQuantity,
        "/definitions/8/expression",
    );
}

#[test]
fn an_excluded_continuous_bound_given_to_a_relation() {
    case(
        |m| definition(m, "related", "Boolean", "overlaps(|>1.0..5.0|, |2.0..3.0|)"),
        LoadCode::ExprInterval,
        "/definitions/8/expression",
    );
}

#[test]
fn an_archetype_of_no_entry_class() {
    case(
        |m| {
            m["data_requirements"][0]["archetype_id"] =
                "openEHR-EHR-COMPOSITION.problem_list.v2".into();
        },
        LoadCode::DataArchetype,
        "/data_requirements/0/archetype_id",
    );
}

#[test]
fn a_path_that_does_not_resolve() {
    case(
        |m| {
            m["data_requirements"][0]["elements"][0]["path"] =
                "/data[at0001]/items[at9999]/value".into();
        },
        LoadCode::DataPath,
        "/data_requirements/0/elements/0/path",
    );
    case(
        |m| {
            m["outputs"][0]["target_path"] = "/content[openEHR-EHR-OBSERVATION.chadsvas_score.v1]/data[at0001]/events[at0002]/data[at0003]/items[at0100]/value".into();
        },
        LoadCode::DataPath,
        "/outputs/0/target_path",
    );
}

#[test]
fn an_rm_type_that_is_no_ancestor() {
    case(
        |m| m["data_requirements"][0]["elements"][0]["rm_type"] = "DV_COUNT".into(),
        LoadCode::DataRmType,
        "/data_requirements/0/elements/0/rm_type",
    );
}

#[test]
fn paths_through_two_events_nodes() {
    case(
        |m| {
            push(
                m,
                "data_requirements",
                json!({
                    "_type": "DATA_REQUIREMENT",
                    "name": "scores",
                    "archetype_id": "openEHR-EHR-OBSERVATION.chadsvas_score.v1",
                    "template_id": "Stroke risk score",
                    "elements": [
                        {"_type": "ELEMENT_BINDING", "name": "first", "path": "/data[at0001]/events[at0002]/data[at0003]/items[at0099]/value", "rm_type": "DV_COUNT"},
                        {"_type": "ELEMENT_BINDING", "name": "second", "path": "/data[at0001]/events[at0005]/data[at0003]/items[at0099]/value", "rm_type": "DV_COUNT"}
                    ],
                    "cardinality": "many"
                }),
            );
            for name in ["scores", "first", "second"] {
                add_term(m, name);
            }
        },
        LoadCode::DataEvents,
        "/data_requirements/1/elements/1/path",
    );
}

#[test]
fn a_first_reduction_without_an_order() {
    case(
        |m| m["data_requirements"][0]["reduction"] = "first".into(),
        LoadCode::DataShape,
        "/data_requirements/0/reduction",
    );
}

#[test]
fn an_input_filled_by_no_requirement() {
    case(
        |m| {
            m["inputs"][1]["data_requirement"] = "absent".into();
            m["inputs"][1]["element"] = "diagnosis".into();
        },
        LoadCode::Input,
        "/inputs/1/data_requirement",
    );
}

/// Adds an `Integer` parameter `threshold`.
fn parameter(default: &'static str, constraint: Option<&'static str>) -> impl FnOnce(&mut Value) {
    move |m: &mut Value| {
        let mut definition = json!({"_type": "PARAMETER_DEFINITION", "name": "threshold", "type": "Integer", "default_value": default});
        if let Some(constraint) = constraint {
            definition["constraint"] = constraint.into();
        }
        push(m, "parameters", definition);
        add_term(m, "threshold");
    }
}

#[test]
fn a_parameter_default_off_its_type_or_constraint() {
    case(
        parameter("\"two\"", None),
        LoadCode::Param,
        "/parameters/0/default_value",
    );
    case(
        parameter("2", Some("value > 5")),
        LoadCode::Param,
        "/parameters/0/default_value",
    );
    assert_eq!(
        refusals(&variant(parameter("7", Some("value > 5")))),
        Vec::new()
    );
}

#[test]
fn a_term_code_with_no_text() {
    case(
        |m| {
            push(
                m,
                "inputs",
                json!({"_type": "INPUT_DEFINITION", "name": "weight", "type": "DV_QUANTITY", "min": 0}),
            );
        },
        LoadCode::TermText,
        "/inputs/2/name",
    );
}

#[test]
fn a_reference_that_names_nothing() {
    case(
        |m| m["terminology"]["codes"][0]["system"] = "loinc".into(),
        LoadCode::TermRef,
        "/terminology/codes/0/system",
    );
    case(
        |m| m["definitions"][7]["expression"] = "sex = #unknown".into(),
        LoadCode::TermRef,
        "/definitions/7/expression",
    );
}

// NOTE: CDS 3.0.0 draft master07, Terminology references: a code system a code reference names carries an `openehr_ids` value.
#[test]
fn a_code_whose_system_has_no_openehr_id() {
    case(
        |m| {
            m["terminology"]["code_systems"][1]
                .as_object_mut()
                .expect("object")
                .remove("openehr_ids");
        },
        LoadCode::TermRef,
        "/terminology/codes/0/system",
    );
}

// NOTE: CDS 3.0.0 draft master12, Terminology codes and URIs.
#[test]
fn a_terminology_code_out_of_its_one_form() {
    case(
        |m| {
            m["original_language"] = json!({
                "_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "ISO_639-1"},
                "code_string": "en"
            });
        },
        LoadCode::JsonMember,
        "/original_language/_type",
    );
    case(
        |m| m["original_language"]["uri"] = "ISO_639-1|en".into(),
        LoadCode::JsonShape,
        "/original_language",
    );
    case(
        |m| m["original_language"]["terminology_id"] = "ISO_639-1(2002)".into(),
        LoadCode::JsonShape,
        "/original_language",
    );
    case(
        |m| m["test_cases"][0]["inputs"][1]["value"]["uri"] = "administrative_gender|female".into(),
        LoadCode::JsonShape,
        "/test_cases/0/inputs/1/value",
    );
}

#[test]
fn an_unversioned_reference_in_a_published_module() {
    case(
        |m| {
            published(m);
            m["terminology"]["code_systems"][1]
                .as_object_mut()
                .expect("object")
                .remove("version");
        },
        LoadCode::TermVersion,
        "/terminology/code_systems/1",
    );
}

#[test]
fn an_openehr_id_in_two_code_systems() {
    case(
        |m| m["terminology"]["code_systems"][1]["openehr_ids"] = json!(["SNOMED-CT"]),
        LoadCode::TermIds,
        "/terminology/code_systems/1/openehr_ids/0",
    );
}

#[test]
fn a_card_summary_with_a_placeholder() {
    case(
        |m| {
            let terms = m["terminology"]["term_definitions"][0]["terms"]
                .as_array_mut()
                .expect("terms");
            let summary = terms
                .iter_mut()
                .find(|t| t["code"] == "card_summary")
                .expect("summary");
            summary["text"] = "Score {cha2ds2_vasc}".into();
        },
        LoadCode::CardText,
        "/cards/0/summary",
    );
}

#[test]
fn a_cell_off_the_cell_rule_or_the_input_type() {
    case(
        |m| m["decision_tables"][0]["rows"][0]["input_entries"][0] = "=> 3".into(),
        LoadCode::TableCell,
        "/decision_tables/0/rows/0/input_entries/0",
    );
    case(
        |m| m["decision_tables"][0]["rows"][0]["input_entries"][0] = ">= 3".into(),
        LoadCode::TableCell,
        "/decision_tables/0/rows/0/input_entries/0",
    );
}

#[test]
fn a_row_of_the_wrong_width_or_entry_type() {
    case(
        |m| {
            m["decision_tables"][0]["rows"][0]["input_entries"]
                .as_array_mut()
                .expect("entries")
                .push("-".into());
        },
        LoadCode::TableShape,
        "/decision_tables/0/rows/0",
    );
    case(
        |m| m["decision_tables"][0]["rows"][0]["output_entries"][0] = "True".into(),
        LoadCode::TableShape,
        "/decision_tables/0/rows/0/output_entries/0",
    );
}

#[test]
fn overlapping_rows_of_a_unique_table() {
    case(
        |m| {
            m["decision_tables"][0]["hit_policy"] = "unique".into();
            m["decision_tables"][0]
                .as_object_mut()
                .expect("object")
                .remove("aggregation");
        },
        LoadCode::TableOverlap,
        "/decision_tables/0/rows/1",
    );
}

#[test]
fn a_complete_table_with_a_gap() {
    case(
        |m| m["decision_tables"][0]["complete"] = true.into(),
        LoadCode::TableIncomplete,
        "/decision_tables/0/inputs/0/allowed_values",
    );
}

#[test]
fn a_priority_table_without_priority_values() {
    case(
        |m| {
            m["decision_tables"][0]["hit_policy"] = "priority".into();
            m["decision_tables"][0]
                .as_object_mut()
                .expect("object")
                .remove("aggregation");
        },
        LoadCode::TablePriority,
        "/decision_tables/0/outputs/0/priority_values",
    );
}

#[test]
fn a_rule_that_emits_nothing_it_names() {
    case(
        |m| m["rule_sets"][0]["rules"][0]["emits"][0] = "absent_card".into(),
        LoadCode::Rule,
        "/rule_sets/0/rules/0/emits/0",
    );
}

#[test]
fn an_output_precision_on_an_integer() {
    case(
        |m| m["outputs"][0]["precision"] = 2.into(),
        LoadCode::Output,
        "/outputs/0/precision",
    );
}

#[test]
fn a_draft_entry_without_a_template() {
    case(
        |m| {
            push(
                m,
                "actions",
                json!({"_type": "ACTION_DEFINITION", "name": "record_score", "kind": "draft_entry", "action_class": "observation_note", "rm_class": "OBSERVATION"}),
            );
            add_term(m, "record_score");
        },
        LoadCode::Action,
        "/actions/0",
    );
}

/// Adds a `plan_activation` of the example work plan setting `target`.
fn plan_action(target: &'static str) -> impl FnOnce(&mut Value) {
    move |m: &mut Value| {
        push(
            m,
            "actions",
            json!({
                "_type": "ACTION_DEFINITION",
                "name": "start_screening",
                "kind": "plan_activation",
                "action_class": "logistics",
                "plan_id": crate::fixture::PLAN_ID,
                "values": [{"_type": "VALUE_BINDING", "target": target, "expression": "cha2ds2_vasc >= 2"}]
            }),
        );
        add_term(m, "start_screening");
    }
}

#[test]
fn a_plan_activation_of_a_plan_not_pinned_or_of_a_wrong_target() {
    case(
        plan_action("urgent"),
        LoadCode::Action,
        "/actions/0/plan_id",
    );
    case(
        plan_action("missing"),
        LoadCode::Action,
        "/actions/0/values/0/target",
    );
}

#[test]
fn an_override_reason_that_names_no_code() {
    case(
        |m| m["cards"][0]["override_reasons"][0] = "too_busy".into(),
        LoadCode::Card,
        "/cards/0/override_reasons/0",
    );
}

#[test]
fn a_citation_of_no_evidence() {
    case(
        |m| m["rule_sets"][0]["rules"][0]["evidence"][0] = "unknown_trial".into(),
        LoadCode::Evidence,
        "/rule_sets/0/rules/0/evidence/0",
    );
}

#[test]
fn an_automation_rule_broken() {
    case(
        |m| m["outputs"][0]["rm_class"] = "INSTRUCTION".into(),
        LoadCode::Automation,
        "/outputs/0/action_class",
    );
    case(
        |m| {
            m["automation_ceiling"] = "unattended_derived".into();
            m["outputs"][0]["action_class"] = "other_clinical".into();
        },
        LoadCode::Automation,
        "/automation_ceiling",
    );
}

// NOTE: CDS 3.0.0 draft master09, ACTION_CLASS: worklist_priority and task_cancel are outside the closed list.
#[test]
fn a_worklist_priority_or_task_cancel_output_is_refused() {
    for class in ["worklist_priority", "task_cancel"] {
        case(
            |m| m["outputs"][0]["action_class"] = class.into(),
            LoadCode::JsonShape,
            "/outputs/0/action_class",
        );
    }
}
