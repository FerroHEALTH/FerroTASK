// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The instances of a parallel repeat (PROC 2.0.0 draft, `REPEAT_SPEC`,
//! "Iterations", and "Group subjects"): every instance created when the
//! repeat is reached, each element bound to `instance_variable` in its
//! instance, the patient focus of each instance with `instance_is_focus`,
//! and the repeat's join with `join_count`.

#![expect(
    clippy::disallowed_types,
    reason = "a test writes the definition and the parameter values as their canonical JSON"
)]

use std::path::Path;

use ferrotask_engine::execution::{Act, Caller, Source};
use ferrotask_engine::group::aggregate::{Member, Progress};
use ferrotask_engine::lifecycle::Necessity;
use ferrotask_engine::phase::{Place, Reached, Supplied, plan_item, reach, repeat_of};
use ferrotask_engine::repeat::instances::{self, InstancesError, Reach, RepeatError};
use ferrotask_testkit::cdr::FixtureCdr;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde_json::{Value, json};

const HELD_IN: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";
const OTHER: &str = "0b5c1e2d-3f4a-4b6c-8d7e-9f0a1b2c3d4e";

fn cdr() -> FixtureCdr {
    FixtureCdr::from_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ferrotask-testkit/fixtures/cdr"),
    )
    .unwrap()
}

fn party(subject: &str) -> Value {
    json!({"_type": "PARTY_REF", "namespace": "ferrotask.test", "type": "PERSON",
           "id": {"_type": "GENERIC_ID", "value": subject, "scheme": "local"}})
}

/// A group-subject round whose task `draw` repeats as `repeat`.
fn plan(context: &Value, repeat: &Value) -> WorkPlan {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {"_type": "DEFINITION_ID", "value": "org.example.ward::openEHR-PROC-WORK_PLAN.round.v1.0.0"},
        "name": {"_type": "DV_TEXT", "value": "Round"},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "subject_kind": "group",
        "context": context,
        "plans": [{"_type": "TASK_PLAN", "id": "p1", "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "round"},
            "body": {"_type": "TASK_GROUP", "id": "body", "archetype_node_id": "id8",
                "name": {"_type": "DV_TEXT", "value": "body"}, "required": true,
                "ordering": "sequential", "join": "all",
                "members": [{"_type": "PERFORMABLE_TASK", "id": "draw", "archetype_node_id": "id9",
                    "name": {"_type": "DV_TEXT", "value": "Draw blood"}, "required": true,
                    "repeat": repeat}]}}]
    }))
    .unwrap()
}

fn patients_plan(join_count: Option<i32>) -> WorkPlan {
    let mut repeat = json!({"_type": "REPEAT_SPEC", "parallel": true,
        "instances": {"_type": "CONTEXT_EXPRESSION", "expression": "patients", "type": "List<PARTY_REF>"},
        "instance_variable": "patient", "instance_is_focus": true});
    if let Some(count) = join_count {
        repeat["join_count"] = json!(count);
    }
    plan(
        &json!([
            {"_type": "PARAMETER_VARIABLE", "name": "patients", "type": "List<PARTY_REF>",
             "patient_derived": false, "is_mandatory": true},
            {"_type": "LOCAL_VARIABLE", "name": "patient", "type": "PARTY_REF", "patient_derived": false}
        ]),
        &repeat,
    )
}

fn patients(subjects: &[&str]) -> Vec<Supplied> {
    vec![Supplied {
        name: "patients".to_owned(),
        r#type: "List<PARTY_REF>".to_owned(),
        value: Value::Array(subjects.iter().map(|subject| party(subject)).collect()),
    }]
}

fn uid(n: u32) -> HierObjectId {
    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{n:012}")).unwrap()
}

fn now() -> ZonedDateTime {
    "2027-01-04T12:00:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .in_tz("UTC")
        .unwrap()
}

/// Reaches the round's body and creates its instances.
async fn instanced(
    plan: &WorkPlan,
    values: &[Supplied],
) -> Result<
    (
        Reached,
        Vec<openehr_proc::draft::proc_2_0::execution::context_value::ContextValue>,
    ),
    RepeatError<ferrotask_testkit::cdr::FixtureError>,
> {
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
    let mut mint = move || {
        next += 1;
        uid(next)
    };
    let mut reached = reach(
        &body,
        &[],
        Place {
            plan_execution: &uid(800),
            parent: None,
        },
        &act,
        &mut mint,
    );
    assert_eq!(
        0,
        reached.tasks.len(),
        "a parallel repeat waits for its instances"
    );
    assert_eq!(1, reached.parallel.len());
    let now = now();
    let bound = instances::reached(
        &cdr(),
        plan,
        values,
        &mut reached,
        Reach {
            work_plan_execution: &uid(700),
            act: &act,
            task_definitions: &[],
            now: &now,
        },
        &mut mint,
    )
    .await?;
    Ok((reached, bound))
}

#[tokio::test]
async fn every_instance_is_created_at_once_with_its_element_bound_and_its_patient_s_ehr() {
    let (reached, bound) = instanced(
        &patients_plan(None),
        &patients(&[
            "synthetic-subject-1",
            "synthetic-subject-2",
            "synthetic-subject-9",
        ]),
    )
    .await
    .unwrap();
    let instances: Vec<_> = reached
        .tasks
        .iter()
        .map(|task| {
            (
                task.iteration,
                task.execution_number,
                task.state.clone(),
                task.ehr_id.as_ref().map(|ehr| ehr.value().to_owned()),
            )
        })
        .collect();
    assert_eq!(
        vec![
            (Some(1), 1, TaskState::Planned, Some(HELD_IN.to_owned())),
            (Some(2), 2, TaskState::Planned, Some(OTHER.to_owned())),
            (Some(3), 3, TaskState::Failed, None),
        ],
        instances,
        "the third patient's EHR does not resolve"
    );
    assert_eq!(3, bound.len());
    for (value, task) in bound.iter().zip(&reached.tasks) {
        assert_eq!("patient", value.variable);
        assert_eq!(
            Some(&task.uid),
            value.scope.as_ref(),
            "scoped to its instance"
        );
    }
}

#[tokio::test]
async fn a_count_of_instances_creates_that_many_without_elements() {
    let plan = plan(
        &json!([]),
        &json!({"_type": "REPEAT_SPEC", "parallel": true, "max_count": 2, "instance_is_focus": false}),
    );
    let (reached, bound) = instanced(&plan, &[]).await.unwrap();
    assert_eq!(2, reached.tasks.len());
    assert_eq!(0, bound.len());
}

#[tokio::test]
async fn instances_that_are_absent_are_refused() {
    let refused = instanced(&patients_plan(None), &[]).await;
    assert!(
        matches!(
            refused,
            Err(RepeatError::Instances(InstancesError::Unknown(_)))
        ),
        "{refused:?}"
    );
}

fn member(state: TaskState) -> Member {
    Member {
        progress: if state == TaskState::Planned {
            Progress::NotEnabled
        } else {
            Progress::Started
        },
        state,
        required: Necessity::Required,
        ended_at: Some(1),
    }
}

#[test]
fn a_join_count_completes_the_repeat_and_closes_its_open_instances() {
    let plan = patients_plan(Some(2));
    let repeat = repeat_of(plan_item(&plan, "draw").unwrap()).unwrap();
    let joined = instances::join(
        repeat,
        &[
            member(TaskState::Completed),
            member(TaskState::Completed),
            member(TaskState::Planned),
        ],
    )
    .unwrap();
    assert_eq!(TaskState::Completed, joined.state);
    assert_eq!(vec![2], joined.close);
    let all = patients_plan(None);
    let open = instances::join(
        repeat_of(plan_item(&all, "draw").unwrap()).unwrap(),
        &[member(TaskState::Completed), member(TaskState::Planned)],
    )
    .unwrap();
    assert_eq!(
        Vec::<usize>::new(),
        open.close,
        "without join_count every instance ends"
    );
}

#[tokio::test]
async fn too_few_instances_for_the_join_count_fail_the_repeat_s_own_execution_at_once() {
    for subjects in [&[][..], &["synthetic-subject-1"][..]] {
        let (reached, bound) = instanced(&patients_plan(Some(2)), &patients(subjects))
            .await
            .unwrap();
        assert_eq!(0, bound.len(), "no instance is created");
        let [repeat] = reached.tasks.as_slice() else {
            panic!("the repeat's own execution only: {:?}", reached.tasks);
        };
        assert_eq!(None, repeat.iteration);
        assert_eq!(TaskState::Failed, repeat.state);
        let Some(ExecutionEvent::TaskTransitionEvent(failed)) = reached.events.last() else {
            panic!("the failure is recorded last");
        };
        let TaskTransitionEvent::TaskTransitionEvent(failed) = failed.as_ref() else {
            panic!("a move");
        };
        let reason = failed.reason.as_deref().unwrap();
        assert_eq!(
            instances::JOIN_UNREACHABLE,
            reason.defining_code.code_string
        );
        assert!(
            reason
                .value
                .contains(&format!("{} instances", subjects.len())),
            "the count is stated: {}",
            reason.value
        );
    }
}
