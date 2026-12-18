// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Each engine move the loader names, with whether a person confirms it
//! (PROC 2.0.0 draft, "Engine moves, confirmation and the never-list",
//! "Plan data context" and "Task priority").

use super::{CHOICE, CULTURES, edited};
use crate::support::{Modules, TRUST, at, example, moves, moves_in, validate, validate_in};
use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_operator_api::artefact::{Move, MoveKind};
use ferrotask_tp::library::{Library, LoadError};
use ferrotask_tp::refusal::Rule;
use ferrotask_tp::template::Templates;
use serde_json::{Value, json};

/// The move `moves` names at `path`.
fn at_path<'m>(moves: &'m [Move], path: &str) -> &'m Move {
    moves
        .iter()
        .find(|found| found.path == path)
        .unwrap_or_else(|| panic!("a move at {path}: {moves:#?}"))
}

/// The worked example with the workflow variable `ward_open`, which reads
/// no patient data.
fn with_workflow_variable(edit: impl FnOnce(&mut Value)) -> Value {
    edited(|d| {
        d["context"].as_array_mut().unwrap().push(json!({
            "_type": "LOCAL_VARIABLE", "name": "ward_open", "type": "Boolean",
            "patient_derived": false
        }));
        edit(d);
    })
}

fn condition(expression: &str) -> Value {
    json!({"_type": "CONTEXT_EXPRESSION", "expression": expression, "type": "Boolean"})
}

#[test]
fn a_choice_on_patient_data_is_confirmed_by_a_person() {
    let found = moves(&example());
    // NOTE: PROC 2.0.0 draft, "Engine moves, confirmation and the never-list": a choice whose guards read a patient-derived variable is a proposal.
    assert_eq!(
        &Move {
            path: CHOICE.to_owned(),
            kind: MoveKind::Choice,
            confirmation: Some("required".to_owned()),
            person_confirms: true,
            authorisation_lifts: false,
        },
        at_path(&found, CHOICE)
    );
}

#[test]
fn a_start_on_workflow_facts_takes_effect_at_once() {
    let document = with_workflow_variable(|d| {
        at(d, CULTURES)["start"] = json!({
            "_type": "START_SPEC", "preconditions": [condition("ward_open")]
        });
    });
    validate(&document).unwrap();
    let path = format!("{CULTURES}/start");
    assert_eq!(
        &Move {
            path: path.clone(),
            kind: MoveKind::Start,
            confirmation: None,
            person_confirms: false,
            authorisation_lifts: false,
        },
        at_path(&moves(&document), &path)
    );
}

#[test]
fn a_start_on_patient_data_is_confirmed_by_a_person() {
    let document = edited(|d| {
        at(d, CULTURES)["start"] = json!({
            "_type": "START_SPEC", "preconditions": [condition("sepsis_likely")]
        });
    });
    validate(&document).unwrap();
    let path = format!("{CULTURES}/start");
    let found = moves(&document);
    let start = at_path(&found, &path);
    assert!(start.person_confirms, "{start:?}");
    assert_eq!(None, start.confirmation, "absent reads as required");
}

#[test]
fn an_explicit_confirmation_is_named_and_none_on_workflow_facts_confirms_nothing() {
    let document = with_workflow_variable(|d| {
        at(d, CULTURES)["exit"] = json!({
            "_type": "EXIT_SPEC", "condition": condition("ward_open"),
            "interrupting": false, "outcome": "cancelled", "confirmation": "none"
        });
    });
    validate(&document).unwrap();
    let path = format!("{CULTURES}/exit");
    let found = moves(&document);
    let exit = at_path(&found, &path);
    assert_eq!(
        (MoveKind::Exit, Some("none"), false),
        (
            exit.kind,
            exit.confirmation.as_deref(),
            exit.person_confirms
        )
    );
}

#[test]
fn an_explicit_required_on_patient_data_is_named_and_confirmed_by_a_person() {
    let document = edited(|d| {
        at(d, CULTURES)["exit"] = json!({
            "_type": "EXIT_SPEC", "condition": condition("sepsis_likely"),
            "interrupting": false, "outcome": "cancelled", "confirmation": "required"
        });
    });
    validate(&document).unwrap();
    let path = format!("{CULTURES}/exit");
    let found = moves(&document);
    let exit = at_path(&found, &path);
    assert_eq!(
        (MoveKind::Exit, Some("required"), true),
        (
            exit.kind,
            exit.confirmation.as_deref(),
            exit.person_confirms
        )
    );
}

#[test]
fn a_state_trigger_takes_the_confirmation_and_kind_of_the_spec_that_holds_it() {
    let document = edited(|d| {
        at(d, CULTURES)["exit"] = json!({
            "_type": "EXIT_SPEC",
            "events": [{"_type": "STATE_TRIGGER", "condition": condition("sepsis_likely"),
                "edge": "becomes_true"}],
            "interrupting": false, "outcome": "cancelled", "confirmation": "required"
        });
    });
    validate(&document).unwrap();
    let path = format!("{CULTURES}/exit/events/0");
    assert_eq!(
        &Move {
            path: path.clone(),
            kind: MoveKind::Exit,
            confirmation: Some("required".to_owned()),
            person_confirms: true,
            authorisation_lifts: false,
        },
        at_path(&moves(&document), &path)
    );
}

#[test]
fn a_literal_priority_takes_effect_at_once() {
    let path = format!("{CULTURES}/priority");
    // NOTE: PROC 2.0.0 draft, "Visual notation": a move from workflow facts takes effect at once and carries no mark.
    assert_eq!(
        &Move {
            path: path.clone(),
            kind: MoveKind::Priority,
            confirmation: None,
            person_confirms: false,
            authorisation_lifts: false,
        },
        at_path(&moves(&example()), &path)
    );
}

#[test]
fn a_priority_on_patient_data_is_confirmed_unless_an_authorisation_lifts_it() {
    let document = edited(|d| {
        d["context"].as_array_mut().unwrap().push(json!({
            "_type": "LOCAL_VARIABLE", "name": "screen_priority", "type": "Terminology_code",
            "patient_derived": true
        }));
        at(d, CULTURES)["priority"] =
            json!({"_type": "CONTEXT_EXPRESSION", "expression": "screen_priority"});
    });
    validate(&document).unwrap();
    let path = format!("{CULTURES}/priority");
    // NOTE: PROC 2.0.0 draft, "Task priority": a priority from patient data waits for a person unless the implementation authorises it.
    assert_eq!(
        &Move {
            path: path.clone(),
            kind: MoveKind::Priority,
            confirmation: None,
            person_confirms: true,
            authorisation_lifts: true,
        },
        at_path(&moves(&document), &path)
    );
}

const TAKE_BLOODS: &str = "org.example.hospital::openEHR-PROC-TASK_DEFINITION.take_bloods.v1.0.0";

/// A library holding a performable task definition whose `priority` is
/// `expression`, over its own `screen_priority`.
fn library_with_priority(expression: &str) -> Library {
    let definition = json!({
        "_type": "TASK_DEFINITION",
        "definition_id": {"_type": "DEFINITION_ID", "value": TAKE_BLOODS},
        "name": {"_type": "DV_TEXT", "value": "Take bloods"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "task_kind": "PERFORMABLE_TASK",
        "context": [{
            "_type": "LOCAL_VARIABLE", "name": "screen_priority", "type": "Terminology_code"
        }],
        "priority": {"_type": "CONTEXT_EXPRESSION", "expression": expression}
    });
    let mut library = Library::default();
    library
        .load(
            &serde_json::to_vec(&definition).expect("writes"),
            &Modules::example(),
            &ProcExpressions,
            &Templates::default(),
            &*TRUST,
        )
        .expect("the task definition loads");
    library
}

/// The worked example with the blood cultures task refining the task
/// definition and stating no priority of its own, and the patient-derived
/// `screen_priority` in its context.
fn refining() -> Value {
    edited(|d| {
        d["context"].as_array_mut().unwrap().push(json!({
            "_type": "LOCAL_VARIABLE", "name": "screen_priority", "type": "Terminology_code",
            "patient_derived": true
        }));
        let task = at(d, CULTURES);
        task.as_object_mut().unwrap().remove("priority");
        task["definition_ref"] = json!({"_type": "DEFINITION_ID", "value": TAKE_BLOODS});
    })
}

#[test]
fn an_inherited_literal_priority_takes_effect_at_once() {
    let library = library_with_priority("[openehr::stat]");
    let document = refining();
    validate_in(&library, &TRUST, &Modules::example(), &document).unwrap();
    // NOTE: PROC 2.0.0 draft, "Task priority": a task takes its task definition's priority, and one from workflow facts carries no mark.
    assert_eq!(
        &Move {
            path: CULTURES.to_owned(),
            kind: MoveKind::Priority,
            confirmation: None,
            person_confirms: false,
            authorisation_lifts: false,
        },
        at_path(&moves_in(&library, &document), CULTURES)
    );
}

#[test]
fn an_inherited_priority_on_patient_data_is_confirmed_unless_an_authorisation_lifts_it() {
    let library = library_with_priority("screen_priority");
    let document = refining();
    validate_in(&library, &TRUST, &Modules::example(), &document).unwrap();
    // NOTE: PROC 2.0.0 draft, "Task priority": the definition's expression reads the plan's patient-derived variable, so a person confirms it.
    assert_eq!(
        &Move {
            path: CULTURES.to_owned(),
            kind: MoveKind::Priority,
            confirmation: None,
            person_confirms: true,
            authorisation_lifts: true,
        },
        at_path(&moves_in(&library, &document), CULTURES)
    );
}

#[test]
fn a_task_with_its_own_priority_records_no_inherited_move() {
    let library = library_with_priority("[openehr::stat]");
    let mut document = refining();
    at(&mut document, CULTURES)["priority"] =
        json!({"_type": "CONTEXT_EXPRESSION", "expression": "[openehr::urgent]"});
    let found = moves_in(&library, &document);
    let priorities: Vec<&str> = found
        .iter()
        .filter(|found| found.kind == MoveKind::Priority)
        .map(|found| found.path.as_str())
        .collect();
    assert_eq!(vec![format!("{CULTURES}/priority")], priorities);
}

#[test]
fn d4_an_inherited_priority_whose_variable_the_plan_declares_loads() {
    let library = library_with_priority("screen_priority");
    validate_in(&library, &TRUST, &Modules::example(), &refining())
        .expect("the plan declares `screen_priority`");
}

#[test]
fn d4_an_inherited_priority_whose_variable_the_plan_lacks_is_refused_at_the_task() {
    let library = library_with_priority("screen_priority");
    let mut document = refining();
    document["context"]
        .as_array_mut()
        .unwrap()
        .retain(|variable| variable["name"] != "screen_priority");
    // NOTE: PROC 2.0.0 draft, "Task priority" and rule D4: the engine evaluates an inherited priority over the plan's context, so the plan must declare what it reads.
    let Err(LoadError::Refused(found)) =
        validate_in(&library, &TRUST, &Modules::example(), &document)
    else {
        panic!("a priority over a variable the plan lacks is refused");
    };
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule(), Rule::D4);
    assert_eq!(found[0].path, CULTURES);
}
