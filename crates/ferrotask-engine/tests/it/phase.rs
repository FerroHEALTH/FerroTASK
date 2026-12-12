// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The phases of a PROC 2.0.0 work plan execution ("Phases"): creation
//! with its refusals, activation with what it reaches, and termination by
//! the aggregate of the top-level plans (rules E1 and E2).

use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::halt::{Halted, Halts};
use ferrotask_engine::phase::{
    Activate, ActivateError, Create, CreateError, HandOffs, OriginError, Place, Supplied, activate,
    create, origin, reach, terminal_status, terminate,
};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::context_event_kind::ContextEventKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::json;

const HASH: &str = "ab";

fn uid(n: u32) -> HierObjectId {
    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{n:012}")).unwrap()
}

fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    }
}

fn caller() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    }
}

fn subject() -> PartyProxy {
    PartyProxy::PartySelf(PartySelf { external_ref: None })
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn task(id: &str) -> serde_json::Value {
    json!({
        "_type": "PERFORMABLE_TASK",
        "id": id,
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": id},
        "required": true
    })
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn group(id: &str, ordering: &str, members: &[serde_json::Value]) -> serde_json::Value {
    json!({
        "_type": "TASK_GROUP",
        "id": id,
        "archetype_node_id": "id8",
        "name": {"_type": "DV_TEXT", "value": id},
        "required": true,
        "ordering": ordering,
        "join": "all",
        "members": members
    })
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn repeated(mut item: serde_json::Value) -> serde_json::Value {
    item["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "max_count": 360,
        "period": {"_type": "Iso8601_duration", "value": "PT6H"},
        "parallel": false,
        "instance_is_focus": false
    });
    item
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn started(mut item: serde_json::Value) -> serde_json::Value {
    item["start"] = json!({
        "_type": "START_SPEC",
        "override": "prohibited",
        "confirmation": "none"
    });
    item
}

/// A work plan whose plans have these bodies, with one mandatory and one
/// optional parameter.
#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn work_plan(plans: Vec<serde_json::Value>) -> WorkPlan {
    let plans: Vec<serde_json::Value> = plans
        .into_iter()
        .enumerate()
        .map(|(index, plan)| {
            let mut plan = plan;
            plan["_type"] = json!("TASK_PLAN");
            plan["id"] = json!(format!("plan{index}"));
            plan["archetype_node_id"] = json!("id2");
            plan["name"] = json!({"_type": "DV_TEXT", "value": "plan"});
            plan
        })
        .collect();
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": "org.example.ward::openEHR-PROC-WORK_PLAN.fluids.v1.0.0"
        },
        "name": {"_type": "DV_TEXT", "value": "Fluids"},
        "archetype_node_id": "id1",
        "original_language": {
            "_type": "Terminology_code",
            "terminology_id": "ISO_639-1",
            "code_string": "en"
        },
        "subject_kind": "individual",
        "context": [
            {
                "_type": "PARAMETER_VARIABLE",
                "name": "target_volume",
                "type": "Integer",
                "patient_derived": false,
                "is_mandatory": true
            },
            {
                "_type": "PARAMETER_VARIABLE",
                "name": "rate",
                "type": "Integer",
                "patient_derived": false,
                "is_mandatory": false,
                "default": {"_type": "CONTEXT_EXPRESSION", "expression": "100", "type": "Integer"}
            }
        ],
        "plans": plans
    }))
    .unwrap()
}

fn plain() -> WorkPlan {
    work_plan(vec![
        json!({"body": group("body", "sequential", &[task("a"), task("b"), task("c")])}),
    ])
}

fn volume() -> Supplied {
    Supplied {
        name: "target_volume".to_owned(),
        r#type: "Integer".to_owned(),
        value: json!(500),
    }
}

fn creating<'a>(
    plan: &'a WorkPlan,
    parameters: &'a [Supplied],
    caller: &'a Caller,
    at: &'a Iso8601DateTime,
    subject: &'a PartyProxy,
) -> Create<'a> {
    Create {
        definition: plan,
        content_hash: HASH,
        loaded: Loaded::Usable,
        manifest: None,
        modules: None,
        subject_kind: &SubjectKind::Individual,
        subject,
        ehr_id: Some(uid(701)),
        time_zone: "Europe/Amsterdam",
        encounter: None,
        based_on: None,
        part_of: None,
        parameters,
        uid: uid(700),
        history_head: uid(702),
        act: Act {
            caller,
            at,
            reason: None,
        },
    }
}

/// Creates from a valid request that `change` may alter.
fn create_with(
    plan: &WorkPlan,
    parameters: &[Supplied],
    change: impl FnOnce(&mut Create<'_>),
) -> Result<ferrotask_engine::phase::Created, CreateError> {
    create_under(&Halts::none(), plan, parameters, change)
}

/// Creates from a valid request under `halts`.
fn create_under(
    halts: &Halts,
    plan: &WorkPlan,
    parameters: &[Supplied],
    change: impl FnOnce(&mut Create<'_>),
) -> Result<ferrotask_engine::phase::Created, CreateError> {
    let (caller, at, subject) = (caller(), at(), subject());
    let mut request = creating(plan, parameters, &caller, &at, &subject);
    change(&mut request);
    create(&request, halts)
}

fn planned() -> WorkPlanExecution {
    let parameters = [volume()];
    create_with(&plain(), &parameters, |_| {})
        .unwrap()
        .execution
}

/// Activates a planned execution of `plan`, minting uids from 1000.
fn activated(
    plan: &WorkPlan,
    execution: &WorkPlanExecution,
    origin: Option<Iso8601DateTime>,
) -> Result<ferrotask_engine::phase::Activated, ActivateError> {
    let (halts, caller, at) = (Halts::none(), caller(), at());
    let mut next = 1000;
    activate(
        &Activate {
            execution,
            definition: plan,
            task_definitions: &[],
            content_hash: HASH,
            origin,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        &halts,
        &mut || {
            next += 1;
            uid(next)
        },
    )
}

mod creation {
    use super::*;

    #[test]
    fn create_makes_a_planned_execution_naming_its_definition() {
        let parameters = [volume()];
        let created = create_with(&plain(), &parameters, |_| {}).unwrap();
        let execution = &created.execution;
        assert_eq!(ExecutionStatus::Planned, execution.status);
        assert_eq!(plain().definition_id, execution.definition);
        assert_eq!(uid(702), execution.history_head);
        assert_eq!(Some(uid(701)), execution.ehr_id);
        assert_eq!("Europe/Amsterdam", execution.time_zone);
        assert_eq!(None, execution.activation_time);
        let ExecutionEvent::ExecutionStatusEvent(event) = &created.events[0] else {
            panic!("{:?}", created.events[0]);
        };
        let ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(event) = event.as_ref() else {
            panic!("{event:?}");
        };
        assert_eq!(uid(700), event.target);
        assert_eq!(ExecutionStatus::Planned, event.to_status);
        assert_eq!(None, event.from_status);
        assert_eq!(EventSource::Performer, event.source);
    }

    #[test]
    fn each_supplied_parameter_is_a_value_and_a_set_event_without_it() {
        let parameters = [volume()];
        let created = create_with(&plain(), &parameters, |_| {}).unwrap();
        assert_eq!(vec![volume()], created.values);
        let ExecutionEvent::ContextEvent(event) = &created.events[1] else {
            panic!("{:?}", created.events[1]);
        };
        assert_eq!("target_volume", event.variable);
        assert_eq!(ContextEventKind::Set, event.kind);
        assert_eq!(2, created.events.len());
    }

    #[test]
    fn an_optional_parameter_left_out_takes_its_default() {
        let parameters = [volume()];
        let created = create_with(&plain(), &parameters, |_| {}).unwrap();
        assert_eq!(vec!["rate".to_owned()], created.defaults);
    }

    #[test]
    fn a_missing_mandatory_parameter_is_refused() {
        assert_eq!(
            Err(CreateError::Missing("target_volume".to_owned())),
            create_with(&plain(), &[], |_| {})
        );
    }

    #[test]
    fn an_ill_typed_parameter_is_refused() {
        let parameters = [Supplied {
            r#type: "String".to_owned(),
            ..volume()
        }];
        assert_eq!(
            Err(CreateError::IllTyped {
                name: "target_volume".to_owned(),
                expected: "Integer".to_owned(),
                found: "String".to_owned(),
            }),
            create_with(&plain(), &parameters, |_| {})
        );
    }

    #[test]
    fn an_unknown_parameter_is_refused() {
        let parameters = [
            volume(),
            Supplied {
                name: "colour".to_owned(),
                ..volume()
            },
        ];
        assert_eq!(
            Err(CreateError::Unknown("colour".to_owned())),
            create_with(&plain(), &parameters, |_| {})
        );
    }

    #[test]
    fn a_parameter_supplied_twice_is_refused() {
        let parameters = [volume(), volume()];
        assert_eq!(
            Err(CreateError::Twice("target_volume".to_owned())),
            create_with(&plain(), &parameters, |_| {})
        );
    }

    #[test]
    fn a_definition_not_loaded_or_not_usable_is_refused() {
        let parameters = [volume()];
        assert_eq!(
            Err(CreateError::NotLoaded),
            create_with(&plain(), &parameters, |request| request.loaded = Loaded::No)
        );
        assert_eq!(
            Err(CreateError::NotUsable),
            create_with(&plain(), &parameters, |request| {
                request.loaded = Loaded::NotUsable;
            })
        );
    }

    #[test]
    fn a_subject_of_another_kind_is_refused() {
        let parameters = [volume()];
        assert_eq!(
            Err(CreateError::SubjectKind {
                given: SubjectKind::Group,
                expected: SubjectKind::Individual,
            }),
            create_with(&plain(), &parameters, |request| {
                request.subject_kind = &SubjectKind::Group;
            })
        );
    }

    #[test]
    fn an_individual_subject_without_an_ehr_is_refused() {
        let parameters = [volume()];
        assert_eq!(
            Err(CreateError::Ehr),
            create_with(&plain(), &parameters, |request| request.ehr_id = None)
        );
    }

    #[test]
    fn a_halted_definition_creates_nothing() {
        let parameters = [volume()];
        let halts = Halts::none().with_artefact(HASH);
        assert_eq!(
            Err(CreateError::Halted(Halted::Artefact)),
            create_under(&halts, &plain(), &parameters, |_| {})
        );
        let global = Halts::global();
        assert_eq!(
            Err(CreateError::Halted(Halted::Global)),
            create_under(&global, &plain(), &parameters, |_| {})
        );
    }
}

mod activation {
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
        let ExecutionEvent::ExecutionStatusEvent(event) = &activated.events[0] else {
            panic!("{:?}", activated.events[0]);
        };
        let ExecutionStatusEvent::ExecutionStatusEvent(data) = event.as_ref() else {
            panic!("{event:?}");
        };
        assert_eq!(
            (Some(ExecutionStatus::Planned), ExecutionStatus::Active),
            (data.from_status.clone(), data.to_status.clone())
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
    fn a_parallel_group_reaches_every_member() {
        let plan = work_plan(vec![json!({
            "body": group("body", "parallel", &[task("a"), task("b"), task("c")])
        })]);
        let activated = activated(&plan, &planned(), None).unwrap();
        assert_eq!(3, activated.reached.tasks.len());
    }

    #[test]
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
            .filter_map(|event| match event {
                ExecutionEvent::TaskTransitionEvent(event) => Some(event),
                _ => None,
            })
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
    fn coded(code: &str) -> serde_json::Value {
        json!({
            "_type": "DV_CODED_TEXT",
            "value": code,
            "defining_code": {
                "_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
                "code_string": code
            }
        })
    }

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
            definition["priority"] = coded(priority);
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
            item["priority"] = coded(priority);
        }
        item
    }

    #[test]
    fn a_task_execution_takes_the_priority_of_its_task_else_of_its_definition() {
        let mut own = task("own");
        own["priority"] = coded("stat");
        let body: PlanItem = serde_json::from_value(group(
            "round",
            "parallel",
            &[
                own,
                refining("inherits", "urgent_check", None),
                refining("overrides", "urgent_check", Some("asap")),
                refining("plain", "plain_check", None),
                task("bare"),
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
        ];
        let tasks: Vec<(&str, Option<&str>)> = reached
            .tasks
            .iter()
            .map(|task| {
                (
                    task.item_id.as_str(),
                    task.priority
                        .as_deref()
                        .map(|priority| priority.defining_code.code_string.as_str()),
                )
            })
            .collect();
        assert_eq!(expected.to_vec(), tasks);
        let created: Vec<(&str, Option<&str>)> = reached
            .events
            .iter()
            .filter_map(|event| match event {
                ExecutionEvent::TaskTransitionEvent(event) => match event.as_ref() {
                    TaskTransitionEvent::ItemExecutionCreatedEvent(created)
                        if !created.is_group =>
                    {
                        Some((
                            created.item_id.as_str(),
                            created
                                .priority
                                .as_deref()
                                .map(|priority| priority.defining_code.code_string.as_str()),
                        ))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(expected.to_vec(), created, "each creation event carries it");
    }
}

mod timeline_origin {
    use super::*;

    /// `plain()` with an optional `surgery` parameter and the timeline
    /// origin `expression`.
    fn surgical(expression: &str) -> WorkPlan {
        let mut plan = serde_json::to_value(plain()).unwrap();
        plan["context"].as_array_mut().unwrap().push(json!({
            "_type": "PARAMETER_VARIABLE",
            "name": "surgery",
            "type": "Iso8601_date_time",
            "patient_derived": false,
            "is_mandatory": false
        }));
        plan["timeline_origin"] = json!({
            "_type": "CONTEXT_EXPRESSION",
            "expression": expression,
            "type": "Iso8601_date_time"
        });
        serde_json::from_value(plan).unwrap()
    }

    fn surgery(value: &str) -> Supplied {
        Supplied {
            name: "surgery".to_owned(),
            r#type: "Iso8601_date_time".to_owned(),
            value: json!(value),
        }
    }

    fn evaluated(plan: &WorkPlan, values: &[Supplied]) -> Result<Option<String>, OriginError> {
        origin(plan, &planned(), values).map(|origin| origin.map(|origin| origin.value))
    }

    #[test]
    fn the_definitions_origin_is_evaluated_over_the_context_values() {
        let plan = surgical("surgery");
        let values = [volume(), surgery("2027-01-05T08:00:00Z")];
        let evaluated = origin(&plan, &planned(), &values).unwrap();
        assert_eq!(
            Some("2027-01-05T09:00:00+01:00"),
            evaluated.as_ref().map(|origin| origin.value.as_str()),
            "the instant, written in the execution's zone"
        );
        let activated = activated(&plan, &planned(), evaluated).unwrap();
        let timeline_origin = activated.execution.timeline_origin.unwrap();
        assert_ne!(at(), *timeline_origin, "the origin is no activation time");
        assert_eq!("2027-01-05T09:00:00+01:00", timeline_origin.value);
    }

    #[test]
    fn a_date_and_time_with_no_offset_is_placed_in_the_executions_zone() {
        let plan = surgical("surgery");
        assert_eq!(
            Some("2027-07-05T08:00:00+02:00".to_owned()),
            evaluated(&plan, &[volume(), surgery("2027-07-05T08:00:00")]).unwrap()
        );
    }

    #[test]
    fn a_definition_with_no_origin_evaluates_none() {
        assert_eq!(None, evaluated(&plain(), &[volume()]).unwrap());
    }

    #[test]
    fn an_origin_set_before_activation_is_not_evaluated() {
        let execution = WorkPlanExecution {
            timeline_origin: Some(Box::new(Iso8601DateTime {
                value: "2027-01-06T08:00:00Z".to_owned(),
            })),
            ..planned()
        };
        let got = origin(&surgical("surgery"), &execution, &[volume()]);
        assert!(matches!(got, Ok(None)), "{got:?}");
    }

    #[test]
    fn an_unknown_origin_is_refused() {
        let got = evaluated(&surgical("surgery"), &[volume()]);
        assert!(matches!(got, Err(OriginError::Unknown)), "{got:?}");
    }

    #[test]
    fn a_value_that_is_no_instant_is_refused() {
        let got = evaluated(
            &surgical("surgery"),
            &[volume(), surgery("the morning of surgery")],
        );
        assert!(matches!(got, Err(OriginError::NotAnInstant)), "{got:?}");
    }

    #[test]
    fn a_value_of_another_type_is_refused() {
        let got = evaluated(&surgical("target_volume"), &[volume()]);
        assert!(matches!(got, Err(OriginError::NotADateTime)), "{got:?}");
    }
}

mod termination {
    use super::*;

    fn top(status: ExecutionStatus) -> TaskPlanExecution {
        TaskPlanExecution {
            uid: uid(801),
            work_plan_execution: uid(700),
            plan_id: "plan0".to_owned(),
            execution_number: 1,
            started_by: None,
            performer: None,
            status,
            start_time: None,
            end_time: None,
        }
    }

    fn active() -> WorkPlanExecution {
        WorkPlanExecution {
            status: ExecutionStatus::Active,
            ..planned()
        }
    }

    #[test]
    fn every_top_level_plan_completed_completes_the_execution() {
        assert_eq!(
            Some(ExecutionStatus::Completed),
            terminal_status(
                &active(),
                &[
                    top(ExecutionStatus::Completed),
                    top(ExecutionStatus::Cancelled)
                ],
                HandOffs::Closed
            )
        );
    }

    #[test]
    fn a_failed_or_abandoned_top_level_plan_ends_the_execution_so() {
        for status in [ExecutionStatus::Failed, ExecutionStatus::Abandoned] {
            assert_eq!(
                Some(status.clone()),
                terminal_status(
                    &active(),
                    &[top(ExecutionStatus::Completed), top(status.clone())],
                    HandOffs::Closed
                )
            );
        }
    }

    #[test]
    fn an_open_plan_keeps_the_execution_running() {
        assert_eq!(
            None,
            terminal_status(
                &active(),
                &[
                    top(ExecutionStatus::Completed),
                    top(ExecutionStatus::Active)
                ],
                HandOffs::Closed
            )
        );
    }

    #[test]
    fn an_open_hand_off_keeps_the_execution_running() {
        assert_eq!(
            None,
            terminal_status(
                &active(),
                &[top(ExecutionStatus::Completed)],
                HandOffs::Open
            )
        );
    }

    #[test]
    fn a_started_plan_does_not_count() {
        let started = TaskPlanExecution {
            started_by: Some(uid(5)),
            ..top(ExecutionStatus::Active)
        };
        assert_eq!(
            Some(ExecutionStatus::Completed),
            terminal_status(
                &active(),
                &[top(ExecutionStatus::Completed), started],
                HandOffs::Closed
            )
        );
    }

    #[test]
    fn a_planned_execution_does_not_terminate_by_aggregate() {
        assert_eq!(
            None,
            terminal_status(
                &planned(),
                &[top(ExecutionStatus::Completed)],
                HandOffs::Closed
            )
        );
    }

    #[test]
    fn terminate_records_the_end_as_an_engine_move() {
        let (ended, event) = terminate(&active(), ExecutionStatus::Completed, &at());
        assert_eq!(ExecutionStatus::Completed, ended.status);
        assert_eq!(Some(Box::new(at())), ended.termination_time);
        let ExecutionEvent::ExecutionStatusEvent(event) = event else {
            panic!("{event:?}");
        };
        let ExecutionStatusEvent::ExecutionStatusEvent(data) = *event else {
            panic!("not a status change");
        };
        assert_eq!(EventSource::System, data.source);
        assert_eq!(None, data.actor);
        assert_eq!(Some(ExecutionStatus::Active), data.from_status);
    }
}

mod updating {
    use super::*;
    use ferrotask_engine::phase::{Update, UpdateError, update};
    use openehr_proc::draft::proc_2_0::history::execution_updated_event::ExecutionUpdatedEvent;

    fn origin() -> Iso8601DateTime {
        Iso8601DateTime {
            value: "2027-01-05T08:00:00Z".to_owned(),
        }
    }

    fn updating<'a>(
        execution: &'a WorkPlanExecution,
        plan: &'a WorkPlan,
        parameters: &'a [Supplied],
        caller: &'a Caller,
        at: &'a Iso8601DateTime,
    ) -> Update<'a> {
        Update {
            execution,
            definition: plan,
            parameters,
            based_on: None,
            encounter: None,
            timeline_origin: Some(origin()),
            act: Act {
                caller,
                at,
                reason: None,
            },
        }
    }

    #[test]
    fn a_planned_execution_takes_its_parameters_and_fields_each_recorded() {
        let (plan, execution, caller, at) = (plain(), planned(), caller(), at());
        let parameters = [volume()];
        let updated = update(&updating(&execution, &plan, &parameters, &caller, &at)).unwrap();
        assert_eq!(
            Some(Box::new(origin())),
            updated.execution.timeline_origin,
            "the record holds the new field"
        );
        let [
            ExecutionEvent::ContextEvent(context),
            ExecutionEvent::ExecutionUpdatedEvent(changed),
        ] = updated.events.as_slice()
        else {
            panic!(
                "a CONTEXT_EVENT and an EXECUTION_UPDATED_EVENT: {:?}",
                updated.events
            );
        };
        assert_eq!(
            ("target_volume", &ContextEventKind::Set),
            (context.variable.as_str(), &context.kind),
            "a parameter is recorded as set, never its value"
        );
        let ExecutionUpdatedEvent {
            target,
            timeline_origin,
            based_on,
            encounter,
            ..
        } = changed;
        assert_eq!(
            (&execution.uid, Some(&origin()), None, None),
            (
                target,
                timeline_origin.as_deref(),
                based_on.as_ref(),
                encounter.as_ref()
            )
        );
        assert_eq!(vec![volume()], updated.values);

        let activated = activated(&plan, &updated.execution, None).unwrap();
        assert_eq!(
            Some(Box::new(origin())),
            activated.execution.timeline_origin,
            "activation keeps the origin set before it"
        );
    }

    #[test]
    fn an_active_execution_or_an_empty_update_is_refused() {
        let (plan, caller, at) = (plain(), caller(), at());
        let active = activated(&plan, &planned(), None).unwrap().execution;
        assert_eq!(
            Err(UpdateError::NotPlanned(ExecutionStatus::Active)),
            update(&updating(&active, &plan, &[], &caller, &at))
        );
        let execution = planned();
        let mut nothing = updating(&execution, &plan, &[], &caller, &at);
        nothing.timeline_origin = None;
        assert_eq!(Err(UpdateError::Nothing), update(&nothing));
        let unknown = [Supplied {
            name: "rate_limit".to_owned(),
            r#type: "Integer".to_owned(),
            value: json!(1),
        }];
        assert_eq!(
            Err(UpdateError::Parameter(CreateError::Unknown(
                "rate_limit".to_owned()
            ))),
            update(&updating(&execution, &plan, &unknown, &caller, &at))
        );
    }
}
