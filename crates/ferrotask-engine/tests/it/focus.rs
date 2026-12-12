// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The focus an item execution is created with (PROC 2.0.0 draft, "Group
//! subjects", item "Patient focus"): `TASK._focus_` evaluated over the plan
//! context, a person's EHR resolved through the CDR port and written into
//! the execution and its creation event, and a person whose EHR does not
//! resolve failing the execution with the coded reason `focus_unresolved`.

#![expect(
    clippy::disallowed_types,
    reason = "a test writes the definition and the parameter values as their canonical JSON"
)]

use std::path::Path;

use ferrotask_engine::execution::{Act, Caller, Source};
use ferrotask_engine::focus::{self, FocusError, Resolution};
use ferrotask_engine::phase::{Place, Supplied, reach};
use ferrotask_testkit::cdr::FixtureCdr;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde_json::json;

const HELD_IN: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

fn cdr() -> FixtureCdr {
    FixtureCdr::from_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ferrotask-testkit/fixtures/cdr"),
    )
    .unwrap()
}

fn party(subject: &str, class: &str) -> serde_json::Value {
    json!({
        "_type": "PARTY_REF",
        "namespace": "ferrotask.test",
        "type": class,
        "id": {"_type": "GENERIC_ID", "value": subject, "scheme": "local"}
    })
}

/// A group-subject round whose one task `draw` has `focus`.
fn plan(focus: &serde_json::Value) -> WorkPlan {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID", "value": "org.example.ward::openEHR-PROC-WORK_PLAN.round.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Round"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "subject_kind": "group",
        "context": [{"_type": "PARAMETER_VARIABLE", "name": "patient", "type": "PARTY_REF",
                     "patient_derived": false, "is_mandatory": true}],
        "plans": [{"_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "round"},
            "body": {"_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "sequential", "join": "all",
                "members": [{"_type": "PERFORMABLE_TASK", "id": "draw", "archetype_node_id": "id9",
                    "name": {"_type": "DV_TEXT", "value": "Draw blood"}, "required": true,
                    "focus": focus}]}}]
    }))
    .unwrap()
}

fn inline(expression: &str) -> serde_json::Value {
    json!({"_type": "CONTEXT_EXPRESSION", "expression": expression, "type": "PARTY_REF"})
}

fn patient(subject: &str) -> Vec<Supplied> {
    vec![Supplied {
        name: "patient".to_owned(),
        r#type: "PARTY_REF".to_owned(),
        value: party(subject, "PERSON"),
    }]
}

fn now() -> ZonedDateTime {
    "2027-01-04T12:00:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .in_tz("UTC")
        .unwrap()
}

fn uid(n: u32) -> HierObjectId {
    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{n:012}")).unwrap()
}

/// What reaching the round's body creates.
fn reached(plan: &WorkPlan) -> ferrotask_engine::phase::Reached {
    let caller = Caller {
        source: Source::Service,
        actor: serde_json::from_value::<PartyProxy>(json!({"_type": "PARTY_SELF"})).unwrap(),
    };
    let at = Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    };
    let act = Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let body = PlanItem::TaskGroup(plan.plans[0].body.clone());
    let mut next = 0;
    reach(
        &body,
        &[],
        Place {
            plan_execution: &uid(800),
            parent: None,
        },
        &act,
        &mut || {
            next += 1;
            uid(next)
        },
    )
}

fn created_ehr(reached: &ferrotask_engine::phase::Reached) -> Option<String> {
    reached.events.iter().find_map(|event| match event {
        ExecutionEvent::TaskTransitionEvent(transition) => match transition.as_ref() {
            TaskTransitionEvent::ItemExecutionCreatedEvent(created) if !created.is_group => {
                Some(created.ehr_id.as_ref().map(|ehr| ehr.value().to_owned()))
            }
            _ => None,
        },
        _ => None,
    })?
}

#[test]
fn a_task_s_focus_evaluates_over_the_plan_context() {
    for expression in ["patient", "$patient"] {
        let focus = plan(&inline(expression));
        let PlanItem::PerformableTask(task) = &focus.plans[0].body.members[0] else {
            panic!("a performable task");
        };
        let value = focus::evaluate(
            &focus,
            task.focus.as_deref().unwrap(),
            &patient("synthetic-subject-1"),
        )
        .unwrap();
        let Some(ObjectRef::PartyRef(party)) = value else {
            panic!("a PARTY_REF: {value:?}");
        };
        assert_eq!("PERSON", party.r#type);
    }
}

#[test]
fn a_library_focus_is_refused() {
    let library = json!({"_type": "CONTEXT_EXPRESSION",
        "library_ref": {"_type": "MODULE_ID", "value": "org.example::ward_library.v1.0.0"},
        "expression_name": "patient", "type": "PARTY_REF"});
    let plan = plan(&library);
    let PlanItem::PerformableTask(task) = &plan.plans[0].body.members[0] else {
        panic!("a performable task");
    };
    assert!(matches!(
        focus::evaluate(&plan, task.focus.as_deref().unwrap(), &[]),
        Err(FocusError::Library)
    ));
}

#[tokio::test]
async fn a_person_s_focus_resolves_to_their_ehr_and_any_other_reference_to_an_object() {
    let cdr = cdr();
    let person: ObjectRef = serde_json::from_value(party("synthetic-subject-1", "PERSON")).unwrap();
    let Resolution::Patient { ehr, .. } = focus::resolve(&cdr, Some(person)).await.unwrap() else {
        panic!("a patient");
    };
    assert_eq!(HELD_IN, ehr.value());
    let unknown: ObjectRef =
        serde_json::from_value(party("synthetic-subject-9", "PERSON")).unwrap();
    assert!(matches!(
        focus::resolve(&cdr, Some(unknown)).await.unwrap(),
        Resolution::Unresolved(_)
    ));
    let ward: ObjectRef = serde_json::from_value(party("ward-3", "ORGANISATION")).unwrap();
    assert!(matches!(
        focus::resolve(&cdr, Some(ward)).await.unwrap(),
        Resolution::Object(_)
    ));
    assert_eq!(Resolution::None, focus::resolve(&cdr, None).await.unwrap());
}

#[tokio::test]
async fn a_reached_task_takes_its_patient_s_focus_and_ehr_with_its_creation_event() {
    let plan = plan(&inline("patient"));
    let mut reached = reached(&plan);
    focus::reached(
        &cdr(),
        &plan,
        &patient("synthetic-subject-1"),
        &mut reached,
        &now(),
    )
    .await
    .unwrap();
    let task = &reached.tasks[0];
    assert_eq!(TaskState::Planned, task.state);
    assert_eq!(Some(HELD_IN), task.ehr_id.as_ref().map(HierObjectId::value));
    assert!(matches!(
        task.focus.as_deref(),
        Some(ObjectRef::PartyRef(_))
    ));
    assert_eq!(Some(HELD_IN.to_owned()), created_ehr(&reached));
}

#[tokio::test]
async fn a_person_whose_ehr_does_not_resolve_fails_the_execution_with_its_reason() {
    let plan = plan(&inline("patient"));
    let mut reached = reached(&plan);
    focus::reached(
        &cdr(),
        &plan,
        &patient("synthetic-subject-9"),
        &mut reached,
        &now(),
    )
    .await
    .unwrap();
    let task = &reached.tasks[0];
    assert_eq!(TaskState::Failed, task.state);
    assert_eq!(None, task.ehr_id);
    let Some(ExecutionEvent::TaskTransitionEvent(failed)) = reached.events.last() else {
        panic!("the failure is recorded last");
    };
    let TaskTransitionEvent::TaskTransitionEvent(failed) = failed.as_ref() else {
        panic!("a move");
    };
    assert_eq!(TaskState::Failed, failed.to_state);
    assert_eq!(
        focus::UNRESOLVED,
        failed.reason.as_deref().unwrap().defining_code.code_string
    );
}
