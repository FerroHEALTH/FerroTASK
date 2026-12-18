// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Each engine move the loader names, with whether a person confirms it
//! (PROC 2.0.0 draft, "Engine moves, confirmation and the never-list",
//! "Plan data context" and "Task priority").

use super::{CHOICE, CULTURES, edited};
use crate::support::{at, example, moves, validate};
use ferrotask_operator_api::artefact::{Move, MoveKind};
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
