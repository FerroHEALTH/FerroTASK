// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A task's priority as the plan's own expression (PROC 2.0.0 draft, "Task
//! priority", rule E29).
#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::condition::context::Origin;
use ferrotask_engine::history::{Attribution, Header};
use ferrotask_engine::priority::{self, Decision};
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use serde_json::{Value, json};

fn plan() -> WorkPlan {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.screen.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "screen"},
        "original_language": {"_type": "Terminology_code",
            "terminology_id": "ISO_639-1", "code_string": "en"},
        "context": [
            {"_type": "LOCAL_VARIABLE", "name": "screen_priority",
             "type": "Terminology_code", "patient_derived": true},
            {"_type": "LOCAL_VARIABLE", "name": "ward_priority", "type": "Terminology_code"}
        ],
        "plans": [{
            "_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": {"_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id3",
                "name": {"_type": "DV_TEXT", "value": "body"},
                "members": [{"_type": "PERFORMABLE_TASK", "id": "cultures",
                    "archetype_node_id": "id4",
                    "name": {"_type": "DV_TEXT", "value": "cultures"}}]}
        }]
    }))
    .unwrap()
}

fn expression(text: &str) -> ContextExpression {
    serde_json::from_value(json!({"_type": "CONTEXT_EXPRESSION", "expression": text})).unwrap()
}

fn value(variable: &str, state: &str, value: Option<Value>) -> ContextValue {
    let mut json = json!({
        "_type": "CONTEXT_VALUE",
        "uid": {"_type": "HIER_OBJECT_ID", "value": "6f1c2d3e-0000-4000-8000-000000000009"},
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

fn stat() -> Value {
    json!({"_type": "Terminology_code", "terminology_id": "openehr", "code_string": "stat"})
}

fn task(priority: Option<&str>, pinned: bool) -> TaskExecution {
    let mut json = json!({
        "_type": "TASK_EXECUTION",
        "uid": {"_type": "HIER_OBJECT_ID", "value": "6f1c2d3e-0000-4000-8000-000000000002"},
        "plan_execution": {"_type": "HIER_OBJECT_ID",
            "value": "6f1c2d3e-0000-4000-8000-000000000003"},
        "item_id": "cultures",
        "execution_number": 1,
        "discretionary": false,
        "state": "available"
    });
    if let Some(code) = priority {
        json["priority"] = json!({"_type": "Terminology_code",
            "terminology_id": "openehr", "code_string": code});
    }
    if pinned {
        json["priority_pinned"] = json!(true);
    }
    serde_json::from_value(json).unwrap()
}

#[test]
fn a_patient_derived_priority_is_proposed_without_an_authorisation_and_applied_with_one() {
    let read = value("screen_priority", "present", Some(stat()));
    let evaluated = priority::evaluate(&plan(), &expression("$screen_priority"), &[&read]).unwrap();
    assert_eq!(Origin::Patient, evaluated.basis.origin);
    assert_eq!(
        vec!["screen_priority".to_owned()],
        evaluated.basis.variables
    );
    let code = evaluated.code.clone().unwrap();
    assert_eq!(
        ("openehr", "stat"),
        (code.terminology_id.as_str(), code.code_string.as_str())
    );
    let open = task(Some("urgent"), false);
    assert_eq!(
        Decision::Propose(code.clone()),
        priority::decide(&open, &evaluated, None)
    );
    assert_eq!(
        Decision::Apply {
            code,
            authorisation: Some("ferrotask.eu::automation_grant.7".to_owned()),
        },
        priority::decide(&open, &evaluated, Some("ferrotask.eu::automation_grant.7"))
    );
}

#[test]
fn a_pinned_priority_stays_when_the_value_changes() {
    let read = value("screen_priority", "present", Some(stat()));
    let evaluated = priority::evaluate(&plan(), &expression("$screen_priority"), &[&read]).unwrap();
    let pinned = task(Some("routine"), true);
    assert_eq!(
        Decision::Keep,
        priority::decide(&pinned, &evaluated, Some("grant"))
    );
}

#[test]
fn a_workflow_priority_applies_and_an_absent_one_sets_none() {
    let read = value("ward_priority", "present", Some(stat()));
    let evaluated = priority::evaluate(&plan(), &expression("$ward_priority"), &[&read]).unwrap();
    assert_eq!(Origin::Workflow, evaluated.basis.origin);
    let Decision::Apply {
        authorisation: None,
        ..
    } = priority::decide(&task(None, false), &evaluated, None)
    else {
        panic!("a priority from workflow facts applies at once");
    };
    assert_eq!(
        Decision::Keep,
        priority::decide(&task(Some("stat"), false), &evaluated, None),
        "a task that holds the value is left"
    );
    let absent = value("screen_priority", "absent", None);
    let evaluated =
        priority::evaluate(&plan(), &expression("$screen_priority"), &[&absent]).unwrap();
    assert!(evaluated.code.is_none());
    assert_eq!(
        Decision::Keep,
        priority::decide(&task(None, false), &evaluated, None)
    );
}

// NOTE: CDS 3.0.0 draft master12, Terminology codes: an engine writes `uri` only on a value that it read with one.
#[test]
fn a_code_read_with_a_uri_is_written_back_with_it_and_one_read_without_with_none() {
    let mut coded = stat();
    coded["uri"] = json!("https://terminology.example.org/openehr/stat");
    let read = value("screen_priority", "present", Some(coded));
    let evaluated = priority::evaluate(&plan(), &expression("$screen_priority"), &[&read]).unwrap();
    let code = evaluated.code.clone().unwrap();
    assert_eq!(
        Some("https://terminology.example.org/openehr/stat"),
        code.uri.as_deref()
    );
    let header = Header::new(
        &"2027-01-04T12:00:00Z[UTC]".parse().unwrap(),
        Attribution::system(),
    );
    let (written, _) = priority::set(header, &task(None, false), Some(code), false).unwrap();
    assert_eq!(
        Some("https://terminology.example.org/openehr/stat"),
        written
            .priority
            .and_then(|priority| priority.uri)
            .as_deref(),
        "the task keeps the uri"
    );
    let plain = value("screen_priority", "present", Some(stat()));
    let evaluated =
        priority::evaluate(&plan(), &expression("$screen_priority"), &[&plain]).unwrap();
    assert_eq!(None, evaluated.code.unwrap().uri, "no uri is made up");
}

#[test]
fn a_constant_is_read_without_a_context_and_an_expression_over_a_variable_is_not() {
    let urgent = priority::constant(&expression("[openehr::urgent]")).unwrap();
    assert_eq!("urgent", urgent.code_string);
    assert!(priority::constant(&expression("$screen_priority")).is_none());
}

#[test]
fn a_constant_the_loader_refuses_gives_no_priority() {
    // NOTE: PROC 2.0.0 draft, "The expression profile": only the four `task priority` codes take the openEHR form.
    for refused in [
        "[openehr::elective]",
        "[openehr(1.0)::stat]",
        "[snomed::stat]",
    ] {
        assert!(
            priority::constant(&expression(refused)).is_none(),
            "{refused}"
        );
    }
}

#[test]
fn setting_a_priority_records_the_change_with_the_authorisation() {
    let open = task(Some("urgent"), false);
    let code = priority::constant(&expression("[openehr::stat]")).unwrap();
    let header = Header::new(
        &"2027-01-04T12:00:00Z[UTC]".parse().unwrap(),
        Attribution::system(),
    )
    .with_authorisation("ferrotask.eu::automation_grant.7".to_owned());
    let (after, event) = priority::set(header, &open, Some(code), false).unwrap();
    assert_eq!(
        Some("stat"),
        after.priority.as_deref().map(|p| p.code_string.as_str())
    );
    assert_eq!(None, after.priority_pinned);
    let event = serde_json::to_value(event.event()).unwrap();
    assert_eq!("ferrotask.eu::automation_grant.7", event["authorisation"]);
    assert_eq!("stat", event["change"]["priority"]["code_string"]);
}

#[test]
fn a_priority_of_another_type_is_refused() {
    let read = value("ward_priority", "present", Some(stat()));
    assert!(matches!(
        priority::evaluate(&plan(), &expression("1 + 1"), &[&read]),
        Err(priority::PriorityError::NotACode { .. })
    ));
}

/// [`plan`] whose task `cultures` takes `priority`.
fn prioritised(priority: &str) -> WorkPlan {
    let mut plan = serde_json::to_value(plan()).unwrap();
    plan["plans"][0]["body"]["members"][0]["priority"] =
        json!({"_type": "CONTEXT_EXPRESSION", "expression": priority});
    serde_json::from_value(plan).unwrap()
}

#[test]
fn only_a_task_with_a_patient_derived_priority_is_grantable() {
    assert_eq!(
        Origin::Patient,
        priority::origin(&plan(), &expression("$screen_priority")).unwrap()
    );
    assert_ne!(
        Origin::Patient,
        priority::origin(&plan(), &expression("$ward_priority")).unwrap()
    );
    let patient = prioritised("$screen_priority");
    let grantable = priority::grantable(&patient, &[]);
    assert_eq!(
        vec!["cultures"],
        grantable.iter().copied().collect::<Vec<_>>(),
        "a group has no priority, and only a plan item is named"
    );
    assert!(!grantable.contains("body") && !grantable.contains("absent"));
    for workflow_or_constant in ["$ward_priority", "[openehr::urgent]"] {
        let plan = prioritised(workflow_or_constant);
        assert!(
            priority::grantable(&plan, &[]).is_empty(),
            "{workflow_or_constant}"
        );
    }
    assert!(priority::grantable(&plan(), &[]).is_empty(), "no priority");
}
