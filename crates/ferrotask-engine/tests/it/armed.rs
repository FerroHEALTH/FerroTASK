// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Preconditions, exit conditions and state triggers evaluated over the
//! values an execution holds (PROC 2.0.0 draft, "Availability",
//! `EXIT_SPEC`, `STATE_TRIGGER`, rule E23).

#![expect(
    clippy::disallowed_types,
    reason = "fixtures built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::condition::armed::{
    Evaluation, Preconditions, TriggerError, exit_condition, preconditions, reads, trigger,
};
use ferrotask_engine::condition::context::Origin;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::state_trigger::StateTrigger;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use serde_json::{Value, json};

fn plan() -> WorkPlan {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "sepsis"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1",
            "code_string": "en"},
        "subject_kind": "individual",
        "context": [
            {"_type": "LOCAL_VARIABLE", "name": "lactate", "type": "Real", "patient_derived": true},
            {"_type": "LOCAL_VARIABLE", "name": "rounds", "type": "Integer", "patient_derived": false}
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

fn condition(expression: &str) -> Value {
    json!({"_type": "CONTEXT_EXPRESSION", "expression": expression, "type": "Boolean"})
}

fn start(conditions: &[&str]) -> StartSpec {
    serde_json::from_value(json!({
        "_type": "START_SPEC",
        "preconditions": conditions.iter().map(|c| condition(c)).collect::<Vec<_>>(),
        "override": "prohibited",
        "confirmation": "required"
    }))
    .unwrap()
}

fn value(variable: &str, state: &str, value: Option<Value>) -> ContextValue {
    let mut json = json!({
        "_type": "CONTEXT_VALUE",
        "uid": {"_type": "HIER_OBJECT_ID", "value": format!("6f1c2d3e-0000-4000-8000-000000000001::{}", variable)},
        "work_plan_execution": {"_type": "HIER_OBJECT_ID",
            "value": "6f1c2d3e-0000-4000-8000-000000000001"},
        "variable": variable,
        "state": state,
        "as_of": {"_type": "Iso8601_date_time", "value": "2027-01-04T12:00:00Z"}
    });
    if let Some(value) = value {
        json["value"] = value;
    }
    serde_json::from_value(json).unwrap()
}

#[test]
fn preconditions_hold_only_when_every_one_is_true() {
    let high = value("lactate", "present", Some(json!(4.5)));
    let rounds = value("rounds", "present", Some(json!(2)));
    let both = start(&["$lactate > 2.0", "$rounds > 1"]);
    let held = preconditions(&plan(), &both, &[&high, &rounds])
        .unwrap()
        .unwrap();
    assert_eq!(Preconditions::Hold, held.verdict);
    assert_eq!(Origin::Patient, held.basis.origin);
    assert_eq!(vec!["lactate".to_owned()], held.basis.variables);
    let low = value("rounds", "present", Some(json!(0)));
    assert_eq!(
        Preconditions::Wait,
        preconditions(&plan(), &both, &[&high, &low])
            .unwrap()
            .unwrap()
            .verdict,
        "one false member keeps the task planned"
    );
    let workflow = preconditions(&plan(), &start(&["$rounds > 1"]), &[&rounds])
        .unwrap()
        .unwrap();
    assert_eq!(Origin::Workflow, workflow.basis.origin);
    assert_eq!(Vec::<String>::new(), workflow.basis.variables);
}

// NOTE: PROC 2.0.0 draft, rule E23: a precondition `lactate > 2` over a lactate that is not
// recorded raises a data_absent proposal; an unknown one keeps the task waiting.
#[test]
fn an_absent_driven_precondition_asks_for_the_data_and_an_unknown_one_waits() {
    let spec = start(&["$lactate > 2.0"]);
    assert_eq!(
        Preconditions::DataAbsent,
        preconditions(&plan(), &spec, &[]).unwrap().unwrap().verdict
    );
    let unknown = value("lactate", "unknown", None);
    assert_eq!(
        Preconditions::Wait,
        preconditions(&plan(), &spec, &[&unknown])
            .unwrap()
            .unwrap()
            .verdict
    );
    let low = value("rounds", "present", Some(json!(0)));
    assert_eq!(
        Preconditions::Wait,
        preconditions(&plan(), &start(&["$lactate > 2.0", "$rounds > 1"]), &[&low])
            .unwrap()
            .unwrap()
            .verdict,
        "a false member waits before an absent one asks"
    );
    let none: StartSpec = serde_json::from_value(json!({
        "_type": "START_SPEC", "override": "prohibited", "confirmation": "required",
        "events": [{"_type": "NOTIFICATION_EVENT", "kind": {"_type": "DV_CODED_TEXT",
            "value": "arrived", "defining_code": {"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"}, "code_string": "at1"}}}]
    }))
    .unwrap();
    assert!(preconditions(&plan(), &none, &[]).unwrap().is_none());
}

#[test]
fn an_exit_condition_fires_on_true_alone() {
    let exit: ExitSpec = serde_json::from_value(json!({
        "_type": "EXIT_SPEC", "condition": condition("$lactate > 2.0"),
        "interrupting": false, "outcome": "cancelled", "confirmation": "required"
    }))
    .unwrap();
    let high = value("lactate", "present", Some(json!(4.5)));
    let low = value("lactate", "present", Some(json!(1.0)));
    let fired = exit_condition(&plan(), &exit, &[&high]).unwrap().unwrap();
    assert!(fired.verdict);
    assert_eq!(Origin::Patient, fired.basis.origin);
    for values in [vec![&low], vec![]] {
        assert!(
            !exit_condition(&plan(), &exit, &values)
                .unwrap()
                .unwrap()
                .verdict
        );
    }
    let unknown = value("lactate", "unknown", None);
    assert!(
        !exit_condition(&plan(), &exit, &[&unknown])
            .unwrap()
            .unwrap()
            .verdict
    );
    assert!(reads(&plan(), exit.condition.as_deref().unwrap(), "lactate").unwrap());
    assert!(!reads(&plan(), exit.condition.as_deref().unwrap(), "rounds").unwrap());
}

fn state_trigger(edge: &str) -> StateTrigger {
    serde_json::from_value(json!({
        "_type": "STATE_TRIGGER", "condition": condition("$lactate > 2.0"), "edge": edge
    }))
    .unwrap()
}

#[test]
fn a_state_trigger_occurs_by_its_edge() {
    let high = value("lactate", "present", Some(json!(4.5)));
    let becomes = state_trigger("becomes_true");
    let at_arming = trigger(&plan(), &becomes, &[&high], Evaluation::Arming).unwrap();
    assert!(!at_arming.verdict.occurs, "becomes_true waits for a change");
    assert!(at_arming.verdict.is_true);
    assert!(
        trigger(
            &plan(),
            &becomes,
            &[&high],
            Evaluation::Since { was_true: false }
        )
        .unwrap()
        .verdict
        .occurs
    );
    assert!(
        !trigger(
            &plan(),
            &becomes,
            &[&high],
            Evaluation::Since { was_true: true }
        )
        .unwrap()
        .verdict
        .occurs,
        "staying true is no change"
    );
    assert!(
        trigger(
            &plan(),
            &state_trigger("is_true"),
            &[&high],
            Evaluation::Arming
        )
        .unwrap()
        .verdict
        .occurs
    );
    let absent = trigger(
        &plan(),
        &becomes,
        &[],
        Evaluation::Since { was_true: false },
    )
    .unwrap();
    assert!(!absent.verdict.occurs && !absent.verdict.is_true);
    assert!(matches!(
        trigger(
            &plan(),
            &state_trigger("sideways"),
            &[&high],
            Evaluation::Arming
        ),
        Err(TriggerError::NotAnEdge(_))
    ));
}
