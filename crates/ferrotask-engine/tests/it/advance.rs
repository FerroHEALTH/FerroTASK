// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's own moves after a reach or an end: the enable of a task
//! with no start condition ("Availability"), the aggregate state of a
//! group over its member executions, the next member of a sequential
//! group ("Phases"), the members a join closes and a task plan's status
//! from its body ("Aggregate state").

use crate::fixture::performable;
use crate::fixture::uid;
use ferrotask_engine::advance::{self, Aggregated};
use ferrotask_engine::execution::{Act, Caller, OpenTask, Source, Work};
use ferrotask_engine::lifecycle::{Commits, Task, WorkedBy};
use ferrotask_engine::phase::{Place, Reached, reach};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::json;

fn at(minute: u32) -> Iso8601DateTime {
    Iso8601DateTime {
        value: format!("2027-01-04T12:{minute:02}:00Z"),
    }
}

fn now() -> jiff::ZonedDateTime {
    "2027-01-04T13:00:00Z"
        .parse::<jiff::Timestamp>()
        .unwrap()
        .in_tz("UTC")
        .unwrap()
}

fn caller() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    }
}

const PERSON: Task = Task {
    worked_by: WorkedBy::Person,
    commits: Commits::NotToEhr,
};

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn started(mut item: serde_json::Value) -> serde_json::Value {
    item["start"] = json!({
        "_type": "START_SPEC",
        "override": "prohibited",
        "confirmation": "none",
        "preconditions": [{"_type": "CONTEXT_EXPRESSION", "expression": "ready", "type": "Boolean"}]
    });
    item
}

#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn group(ordering: &str, join: &str, members: &[serde_json::Value]) -> PlanItem {
    serde_json::from_value(json!({
        "_type": "TASK_GROUP",
        "id": "g",
        "archetype_node_id": "id1",
        "name": {"_type": "DV_TEXT", "value": "A group"},
        "required": true,
        "ordering": ordering,
        "join": join,
        "members": members
    }))
    .unwrap()
}

/// Reaches `item` as a plan's body, with uids minted from 100.
fn reached(item: &PlanItem) -> Reached {
    let plan = uid(1);
    let caller = caller();
    let time = at(0);
    let act = Act {
        caller: &caller,
        at: &time,
        reason: None,
    };
    let mut next = 100;
    reach(
        item,
        &[],
        Place {
            plan_execution: &plan,
            parent: None,
        },
        &act,
        &mut || {
            next += 1;
            uid(next)
        },
    )
}

fn records(reached: &Reached) -> Vec<ItemExecution> {
    reached
        .groups
        .iter()
        .cloned()
        .map(ItemExecution::from)
        .chain(reached.tasks.iter().cloned().map(ItemExecution::from))
        .collect()
}

/// Puts the task `item_id` among `records` in `state`, with the times a
/// task in that state has.
fn set(records: &mut [ItemExecution], item_id: &str, state: &TaskState, minute: u32) {
    for record in records.iter_mut() {
        if let ItemExecution::TaskExecution(task) = record
            && task.item_id == item_id
        {
            task.available_time = Some(Box::new(at(minute)));
            if !matches!(state, TaskState::Available | TaskState::Cancelled) {
                task.start_time = Some(Box::new(at(minute)));
            }
            if matches!(
                state,
                TaskState::Completed | TaskState::Cancelled | TaskState::Failed
            ) {
                task.end_time = Some(Box::new(at(minute)));
            }
            task.state = state.clone();
        }
    }
}

fn aggregated(item: &PlanItem, records: &[ItemExecution]) -> Aggregated {
    let Some(ItemExecution::GroupExecution(group)) = records.first() else {
        panic!("the group comes first");
    };
    let records: Vec<&ItemExecution> = records.iter().collect();
    advance::aggregate(item, group, &records, &[])
        .unwrap()
        .unwrap()
}

fn next_of(item: &PlanItem, records: &[ItemExecution]) -> Option<String> {
    let (PlanItem::TaskGroup(definition), Some(ItemExecution::GroupExecution(group))) =
        (item, records.first())
    else {
        panic!("a task group first");
    };
    let records: Vec<&ItemExecution> = records.iter().collect();
    advance::next(definition, group, &records, &[])
        .unwrap()
        .map(|member| ferrotask_engine::phase::item_id(member).to_owned())
}

mod availability {
    use super::*;

    #[test]
    fn a_reached_task_with_no_start_is_enabled_by_the_engine() {
        let item = group("sequential", "all", &[performable("t0"), performable("t1")]);
        let reached = reached(&item);
        let first = &reached.tasks[0];
        let PlanItem::TaskGroup(definition) = &item else {
            panic!("a task group")
        };
        let (enabled, _event) = advance::enable(first, &definition.members[0], PERSON, &now())
            .unwrap()
            .unwrap();
        assert_eq!(enabled.state, TaskState::Available);
        assert!(enabled.available_time.is_some());
    }

    #[test]
    fn a_reached_task_with_a_start_waits() {
        let item = group("sequential", "all", &[started(performable("t0"))]);
        let reached = reached(&item);
        let PlanItem::TaskGroup(definition) = &item else {
            panic!("a task group")
        };
        let enabled =
            advance::enable(&reached.tasks[0], &definition.members[0], PERSON, &now()).unwrap();
        assert!(enabled.is_none());
    }

    #[test]
    fn a_task_with_an_earliest_start_waits() {
        let item = group("sequential", "all", &[performable("t0")]);
        let mut reached = reached(&item);
        reached.tasks[0].earliest_start = Some(Box::new(at(30)));
        let PlanItem::TaskGroup(definition) = &item else {
            panic!("a task group")
        };
        let enabled =
            advance::enable(&reached.tasks[0], &definition.members[0], PERSON, &now()).unwrap();
        assert!(enabled.is_none());
    }
}

mod sequential {
    use super::*;

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the test's fixtures and wire assertions are JSON"
    )]
    fn a_parallel_repeat_not_yet_reached_leaves_the_group_open_and_is_next() {
        let mut repeated = performable("t1");
        repeated["repeat"] = json!({
            "_type": "REPEAT_SPEC",
            "parallel": true,
            "max_count": 3,
            "instance_is_focus": false
        });
        let item = group("sequential", "all", &[performable("t0"), repeated]);
        let mut records = records(&reached(&item));
        set(&mut records, "t0", &TaskState::Completed, 5);
        assert_eq!(
            aggregated(&item, &records).state,
            TaskState::Underway,
            "a repeat with no instance yet has not ended"
        );
        assert_eq!(next_of(&item, &records), Some("t1".to_owned()));
    }

    #[test]
    fn a_sequential_group_reaches_its_first_member_only() {
        let item = group("sequential", "all", &[performable("t0"), performable("t1")]);
        let records = records(&reached(&item));
        assert_eq!(records.len(), 2);
        assert_eq!(aggregated(&item, &records).state, TaskState::Planned);
        assert_eq!(next_of(&item, &records), None);
    }

    #[test]
    fn the_group_is_available_while_its_current_member_is() {
        let item = group("sequential", "all", &[performable("t0"), performable("t1")]);
        let mut records = records(&reached(&item));
        set(&mut records, "t0", &TaskState::Available, 1);
        assert_eq!(aggregated(&item, &records).state, TaskState::Available);
    }

    #[test]
    fn a_member_s_end_reaches_the_next_member() {
        let item = group("sequential", "all", &[performable("t0"), performable("t1")]);
        let mut records = records(&reached(&item));
        set(&mut records, "t0", &TaskState::Completed, 1);
        assert_eq!(next_of(&item, &records).as_deref(), Some("t1"));
        assert_eq!(aggregated(&item, &records).state, TaskState::Underway);
    }

    #[test]
    fn the_group_completes_when_its_last_member_ends() {
        let item = group("sequential", "all", &[performable("t0"), performable("t1")]);
        let mut grown = reached(&item);
        let mut second = grown.tasks[0].clone();
        second.uid = uid(900);
        second.item_id = "t1".to_owned();
        grown.tasks.push(second);
        let mut records = records(&grown);
        set(&mut records, "t0", &TaskState::Completed, 1);
        set(&mut records, "t1", &TaskState::Completed, 2);
        assert_eq!(next_of(&item, &records), None);
        assert_eq!(aggregated(&item, &records).state, TaskState::Completed);
    }

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the test's fixtures and wire assertions are JSON"
    )]
    fn a_deferred_sequential_repeat_keeps_its_member_open() {
        let mut repeated = performable("t0");
        repeated["repeat"] = json!({
            "_type": "REPEAT_SPEC",
            "parallel": false,
            "max_count": 3,
            "instance_is_focus": false,
            "until_condition": {"_type": "CONTEXT_EXPRESSION", "expression": "ready", "type": "Boolean"}
        });
        let item = group("sequential", "all", &[repeated, performable("t1")]);
        let mut records = records(&reached(&item));
        set(&mut records, "t0", &TaskState::Completed, 1);
        let Some(ItemExecution::GroupExecution(execution)) = records.first() else {
            panic!("the group comes first");
        };
        let PlanItem::TaskGroup(definition) = &item else {
            panic!("a task group");
        };
        let ended = records
            .iter()
            .find_map(|record| match record {
                ItemExecution::TaskExecution(task) if task.item_id == "t0" => {
                    Some(task.uid.clone())
                }
                _ => None,
            })
            .unwrap();
        let deferred = [ended];
        let held: Vec<&ItemExecution> = records.iter().collect();
        assert_eq!(
            TaskState::Underway,
            advance::aggregate(&item, execution, &held, &deferred)
                .unwrap()
                .unwrap()
                .state,
            "the deferred repeat is open, and it was started"
        );
        assert_eq!(
            None,
            advance::next(definition, execution, &held, &deferred).unwrap(),
            "the next member waits for the deferred repeat"
        );
        assert_eq!(next_of(&item, &records).as_deref(), Some("t1"));
    }

    #[test]
    fn a_required_member_s_failure_ends_the_group_and_reaches_no_more() {
        let item = group("sequential", "all", &[performable("t0"), performable("t1")]);
        let mut records = records(&reached(&item));
        set(&mut records, "t0", &TaskState::Failed, 1);
        let aggregated = aggregated(&item, &records);
        assert_eq!(aggregated.state, TaskState::Failed);
        assert_eq!(aggregated.close, Vec::<HierObjectId>::new());
        let Some(ItemExecution::GroupExecution(group)) = records.first_mut() else {
            panic!("a task group")
        };
        group.state = TaskState::Failed;
        assert_eq!(next_of(&item, &records), None);
    }
}

mod parallel {
    use super::*;

    #[test]
    fn a_join_of_any_completes_on_one_member_and_closes_the_others() {
        let item = group("parallel", "any", &[performable("t0"), performable("t1")]);
        let mut records = records(&reached(&item));
        set(&mut records, "t0", &TaskState::Completed, 1);
        set(&mut records, "t1", &TaskState::Available, 1);
        let aggregated = aggregated(&item, &records);
        assert_eq!(aggregated.state, TaskState::Completed);
        let open = records
            .iter()
            .find_map(|record| match record {
                ItemExecution::TaskExecution(task) if task.item_id == "t1" => {
                    Some(task.uid.clone())
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(aggregated.close, vec![open]);
    }

    #[test]
    fn a_closed_task_nobody_started_is_cancelled_and_a_person_s_started_one_held() {
        let item = group("parallel", "any", &[performable("t0"), performable("t1")]);
        let mut grown = reached(&item);
        grown.tasks[0].state = TaskState::Available;
        grown.tasks[1].state = TaskState::Underway;
        let scope: Vec<OpenTask<'_>> = grown
            .tasks
            .iter()
            .map(|execution| OpenTask {
                execution,
                work: Work::Person,
                commits: Commits::NotToEhr,
            })
            .collect();
        let closed = advance::close(&scope, &uid(2), &now(), &mut || uid(800)).unwrap();
        assert_eq!(closed.tasks.len(), 1);
        assert_eq!(closed.tasks[0].state, TaskState::Cancelled);
        assert_eq!(closed.holds.len(), 1);
        assert_eq!(closed.holds[0].task_execution, grown.tasks[1].uid);
        assert_eq!(closed.events.len(), 2);
    }
}

mod plans {
    use super::*;

    fn plan(status: ExecutionStatus) -> TaskPlanExecution {
        TaskPlanExecution {
            uid: uid(1),
            work_plan_execution: uid(2),
            plan_id: "main".to_owned(),
            execution_number: 1,
            started_by: None,
            performer: None,
            status,
            start_time: Some(Box::new(at(0))),
            end_time: None,
        }
    }

    #[test]
    fn a_plan_is_active_while_its_body_is_open() {
        for body in [
            TaskState::Planned,
            TaskState::Available,
            TaskState::Underway,
        ] {
            assert_eq!(
                advance::plan_status(&body).unwrap(),
                ExecutionStatus::Active
            );
        }
        assert_eq!(
            advance::plan_status(&TaskState::Suspended).unwrap(),
            ExecutionStatus::Suspended
        );
        assert!(
            advance::plan_moved(&plan(ExecutionStatus::Active), &TaskState::Underway, &now())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_plan_ends_as_its_body_ends() {
        for (body, status) in [
            (TaskState::Completed, ExecutionStatus::Completed),
            (TaskState::Cancelled, ExecutionStatus::Cancelled),
            (TaskState::Abandoned, ExecutionStatus::Abandoned),
            (TaskState::Failed, ExecutionStatus::Failed),
        ] {
            let (moved, _event) =
                advance::plan_moved(&plan(ExecutionStatus::Active), &body, &now())
                    .unwrap()
                    .unwrap();
            assert_eq!(moved.status, status);
            assert!(moved.end_time.is_some());
        }
    }

    #[test]
    fn a_group_s_aggregate_move_stamps_its_times() {
        let item = group("sequential", "all", &[performable("t0")]);
        let reached = reached(&item);
        let group = &reached.groups[0];
        let (underway, _) = advance::group_moved(group, TaskState::Underway, &now())
            .unwrap()
            .unwrap();
        assert!(underway.start_time.is_some());
        let (ended, _) = advance::group_moved(&underway, TaskState::Completed, &now())
            .unwrap()
            .unwrap();
        assert!(ended.end_time.is_some());
        assert!(
            advance::group_moved(&ended, TaskState::Completed, &now())
                .unwrap()
                .is_none()
        );
    }
}
