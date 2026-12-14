// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Activating an execution, and what it reaches.

use super::*;

#[test]
fn activate_moves_the_execution_to_active_at_its_time() {
    let activated = activated(&plain(), &planned(), None).unwrap();
    let execution = &activated.execution;
    assert_eq!(ExecutionStatus::Active, execution.status);
    assert_eq!(Some(Box::new(at())), execution.activation_time);
    assert_eq!(
        Some(Box::new(at())),
        execution.timeline_origin,
        "no origin: the activation time"
    );
    assert_eq!(
        vec![(uid(700), ExecutionStatus::Active)],
        crate::fixture::statuses(&activated.events[..1])
    );
}

#[test]
fn the_evaluated_origin_is_the_timeline_origin() {
    let origin = Iso8601DateTime {
        value: "2027-01-05T08:00:00Z".to_owned(),
    };
    let activated = activated(&plain(), &planned(), Some(origin.clone())).unwrap();
    assert_eq!(Some(Box::new(origin)), activated.execution.timeline_origin);
}

#[test]
fn an_origin_set_before_activation_is_kept() {
    let set = Iso8601DateTime {
        value: "2027-01-06T08:00:00Z".to_owned(),
    };
    let execution = WorkPlanExecution {
        timeline_origin: Some(Box::new(set.clone())),
        ..planned()
    };
    let evaluated = Iso8601DateTime {
        value: "2027-01-05T08:00:00Z".to_owned(),
    };
    let activated = activated(&plain(), &execution, Some(evaluated)).unwrap();
    assert_eq!(Some(Box::new(set)), activated.execution.timeline_origin);
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn each_top_level_plan_gets_a_plan_execution() {
    let plan = work_plan(vec![
        json!({"body": group("first", "sequential", &[task("a")])}),
        started(json!({"body": group("second", "sequential", &[task("b")])})),
    ]);
    let activated = activated(&plan, &planned(), None).unwrap();
    let plans: Vec<_> = activated
        .plans
        .iter()
        .map(|plan| {
            (
                plan.plan_id.as_str(),
                plan.status.clone(),
                plan.start_time.is_some(),
            )
        })
        .collect();
    assert_eq!(
        vec![
            ("plan0", ExecutionStatus::Active, true),
            ("plan1", ExecutionStatus::Planned, false),
        ],
        plans,
        "a plan with a start waits in planned"
    );
    assert_eq!(
        vec!["a"],
        activated
            .reached
            .tasks
            .iter()
            .map(|task| task.item_id.as_str())
            .collect::<Vec<_>>(),
        "only the started plan reaches its body"
    );
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn a_plan_a_sub_plan_or_hand_off_task_names_is_not_started_at_activation() {
    // NOTE: PROC 2.0.0 draft, WORK_PLAN.top_level_plans: the plans no SUB_PLAN_TASK
    // or HAND_OFF_TASK names in target_plan are the plans started at activation.
    let sub_plan = json!({
        "_type": "SUB_PLAN_TASK",
        "id": "go_sub",
        "archetype_node_id": "id10",
        "name": {"_type": "DV_TEXT", "value": "go_sub"},
        "required": true,
        "target_plan": "plan1"
    });
    let hand_off = json!({
        "_type": "HAND_OFF_TASK",
        "id": "go_on",
        "archetype_node_id": "id11",
        "name": {"_type": "DV_TEXT", "value": "go_on"},
        "required": true,
        "blocking": false,
        "target_plan": "plan2"
    });
    let plan = work_plan(vec![
        json!({"body": group("first", "parallel", &[task("a"), sub_plan])}),
        json!({"body": group("second", "sequential", &[group("inner", "sequential", &[task("b"), hand_off])])}),
        json!({"body": group("third", "sequential", &[task("c")])}),
        json!({"body": group("fourth", "sequential", &[task("d")])}),
    ]);
    assert_eq!(
        vec!["plan0", "plan3"],
        ferrotask_engine::phase::top_level_plans(&plan)
            .iter()
            .map(|plan| plan.id.as_str())
            .collect::<Vec<_>>()
    );
    let activated = activated(&plan, &planned(), None).unwrap();
    assert_eq!(
        vec!["plan0", "plan3"],
        activated
            .plans
            .iter()
            .map(|plan| plan.plan_id.as_str())
            .collect::<Vec<_>>(),
        "only the top-level plans get a plan execution"
    );
    let mut tasks: Vec<_> = activated
        .reached
        .tasks
        .iter()
        .map(|task| task.item_id.as_str())
        .collect();
    tasks.sort_unstable();
    assert_eq!(
        vec!["a", "d", "go_sub"],
        tasks,
        "a named plan's body is not reached at activation"
    );
}

#[test]
fn a_sequential_group_reaches_its_first_member_only() {
    let activated = activated(&plain(), &planned(), None).unwrap();
    let tasks: Vec<_> = activated
        .reached
        .tasks
        .iter()
        .map(|task| {
            (
                task.item_id.as_str(),
                task.state.clone(),
                task.execution_number,
            )
        })
        .collect();
    assert_eq!(vec![("a", TaskState::Planned, 1)], tasks);
    assert_eq!(1, activated.reached.groups.len(), "the body group");
    assert_eq!(
        Some(activated.reached.groups[0].uid.clone()),
        activated.reached.tasks[0].parent
    );
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn a_parallel_group_reaches_every_member() {
    let plan = work_plan(vec![json!({
        "body": group("body", "parallel", &[task("a"), task("b"), task("c")])
    })]);
    let activated = activated(&plan, &planned(), None).unwrap();
    assert_eq!(3, activated.reached.tasks.len());
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn a_repeat_reaches_its_first_iteration_only() {
    let plan = work_plan(vec![json!({
        "body": group("body", "sequential", &[repeated(task("dose"))])
    })]);
    let activated = activated(&plan, &planned(), None).unwrap();
    let tasks: Vec<_> = activated
        .reached
        .tasks
        .iter()
        .map(|task| (task.item_id.as_str(), task.iteration))
        .collect();
    assert_eq!(
        vec![("dose", Some(1))],
        tasks,
        "a 90-day four-times-daily repeat holds one iteration"
    );
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn a_group_with_a_start_reaches_no_member() {
    let plan = work_plan(vec![json!({
        "body": group("body", "sequential", &[started(group("later", "parallel", &[task("a")]))])
    })]);
    let activated = activated(&plan, &planned(), None).unwrap();
    assert_eq!(0, activated.reached.tasks.len());
    assert_eq!(2, activated.reached.groups.len());
}

#[test]
fn every_reached_execution_has_its_creation_event() {
    let activated = activated(&plain(), &planned(), None).unwrap();
    let created: Vec<_> = activated
        .events
        .iter()
        .filter_map(|event| {
            let change = ferrotask_engine::history::read::change(event.event())?;
            change.contains_key("plan_execution").then_some(change)
        })
        .filter(|change| change.contains_key("item_id"))
        .collect();
    assert_eq!(2, created.len(), "the body group and its first task");
}

#[test]
fn an_execution_that_is_not_planned_is_not_activated() {
    let execution = WorkPlanExecution {
        status: ExecutionStatus::Active,
        ..planned()
    };
    assert_eq!(
        Err(ActivateError::NotPlanned(ExecutionStatus::Active)),
        activated(&plain(), &execution, None)
    );
}

#[test]
fn a_halted_definition_is_not_activated() {
    let (halts, caller, at) = (Halts::global(), caller(), at());
    let got = activate(
        &Activate {
            execution: &planned(),
            definition: &plain(),
            task_definitions: &[],
            content_hash: HASH,
            origin: None,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        &halts,
        &mut || uid(1),
    );
    assert_eq!(Err(ActivateError::Halted(Halted::Global)), got);
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn reach_creates_nothing_beyond_a_choice_group() {
    let choice: PlanItem = serde_json::from_value(json!({
        "_type": "CHOICE_GROUP",
        "id": "choose",
        "archetype_node_id": "id5",
        "name": {"_type": "DV_TEXT", "value": "choose"},
        "required": true,
        "choice_kind": "performer",
        "override": "prohibited",
        "confirmation": "none",
        "branches": [{
            "_type": "CHOICE_BRANCH",
            "id": "only",
            "is_default": true,
            "body": group("branch", "sequential", &[task("a")])
        }]
    }))
    .unwrap();
    let caller = caller();
    let at = at();
    let reached = reach(
        &choice,
        &[],
        Place {
            plan_execution: &uid(800),
            parent: None,
        },
        &Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        &mut || uid(1),
    );
    assert_eq!((1, 0), (reached.groups.len(), reached.tasks.len()));
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn priority(code: &str) -> serde_json::Value {
    json!({"_type": "CONTEXT_EXPRESSION", "expression": format!("[openehr::{code}]")})
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn task_definition(name: &str, priority: Option<&str>) -> TaskDefinition {
    let mut definition = json!({
        "_type": "TASK_DEFINITION",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": format!("org.example.ward::openEHR-PROC-TASK_DEFINITION.{name}.v1.0.0")
        },
        "name": {"_type": "DV_TEXT", "value": name},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "task_kind": "performable"
    });
    if let Some(priority) = priority {
        definition["priority"] = self::priority(priority);
    }
    serde_json::from_value(definition).unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn refining(id: &str, definition: &str, priority: Option<&str>) -> serde_json::Value {
    let mut item = task(id);
    item["definition_ref"] = json!({
        "_type": "DEFINITION_ID",
        "value": format!("org.example.ward::openEHR-PROC-TASK_DEFINITION.{definition}.v1.0.0")
    });
    if let Some(priority) = priority {
        item["priority"] = self::priority(priority);
    }
    item
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn a_task_execution_takes_the_priority_of_its_task_else_of_its_definition() {
    let mut own = task("own");
    own["priority"] = priority("stat");
    let mut reads = task("reads");
    reads["priority"] = json!({"_type": "CONTEXT_EXPRESSION", "expression": "$screen_priority"});
    let body: PlanItem = serde_json::from_value(group(
        "round",
        "parallel",
        &[
            own,
            refining("inherits", "urgent_check", None),
            refining("overrides", "urgent_check", Some("asap")),
            refining("plain", "plain_check", None),
            task("bare"),
            reads,
        ],
    ))
    .unwrap();
    let definitions = [
        task_definition("urgent_check", Some("urgent")),
        task_definition("plain_check", None),
    ];
    let caller = caller();
    let at = at();
    let mut next = 0;
    let reached = reach(
        &body,
        &definitions,
        Place {
            plan_execution: &uid(800),
            parent: None,
        },
        &Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        &mut || {
            next += 1;
            uid(next)
        },
    );
    let expected = [
        ("own", Some("stat")),
        ("inherits", Some("urgent")),
        ("overrides", Some("asap")),
        ("plain", None),
        ("bare", None),
        ("reads", None),
    ];
    let tasks: Vec<(&str, Option<&str>)> = reached
        .tasks
        .iter()
        .map(|task| {
            (
                task.item_id.as_str(),
                task.priority
                    .as_deref()
                    .map(|priority| priority.code_string.as_str()),
            )
        })
        .collect();
    assert_eq!(expected.to_vec(), tasks);
    let created: Vec<(&str, Option<&str>)> = reached
        .events
        .iter()
        .filter_map(|event| {
            let change = ferrotask_engine::history::read::change(event.event())?;
            (change.get("_type")? == "TASK_EXECUTION").then(|| {
                (
                    change["item_id"].as_str().unwrap(),
                    change
                        .get("priority")
                        .map(|priority| priority["code_string"].as_str().unwrap()),
                )
            })
        })
        .collect();
    assert_eq!(expected.to_vec(), created, "each creation event carries it");
}
