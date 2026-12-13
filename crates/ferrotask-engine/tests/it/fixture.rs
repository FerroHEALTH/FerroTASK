// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executions, plans, tasks and callers the execution and control\noperation cases build, one copy each.

use std::path::Path;

use ferrotask_engine::execution::{Caller, OpenTask, Source, Work};
use ferrotask_engine::lifecycle::Commits;
use ferrotask_testkit::cdr::FixtureCdr;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;

pub(crate) const WORK_PLAN: &str = "org.example.ward::openEHR-PROC-WORK_PLAN.sepsis_bundle.v1.2.0";

pub(crate) fn uid(n: u32) -> HierObjectId {
    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{n:012}")).unwrap()
}

pub(crate) fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    }
}

pub(crate) fn caller(source: Source) -> Caller {
    Caller {
        source,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    }
}

/// A task execution of item `item` in state `state`, number 1, in group 900.
pub(crate) fn task(n: u32, item: &str, state: TaskState) -> TaskExecution {
    TaskExecution {
        uid: uid(n),
        plan_execution: uid(800),
        item_id: item.to_owned(),
        iteration: Some(2),
        parent: Some(uid(900)),
        state,
        ..blank_task()
    }
}

pub(crate) fn execution(status: ExecutionStatus) -> WorkPlanExecution {
    WorkPlanExecution {
        uid: uid(700),
        definition: DefinitionId {
            value: WORK_PLAN.to_owned(),
        },
        manifest: None,
        modules: None,
        subject_kind: SubjectKind::Individual,
        subject: Box::new(PartyProxy::PartySelf(PartySelf { external_ref: None })),
        ehr_id: Some(uid(701)),
        time_zone: "Europe/Amsterdam".to_owned(),
        encounter: None,
        based_on: None,
        part_of: None,
        replaces: None,
        replaced_by: None,
        status,
        created_time: at(),
        activation_time: None,
        timeline_origin: None,
        termination_time: None,
        history_head: uid(702),
    }
}

pub(crate) fn plan(n: u32, status: ExecutionStatus) -> TaskPlanExecution {
    TaskPlanExecution {
        uid: uid(n),
        work_plan_execution: uid(700),
        plan_id: format!("plan{n}"),
        execution_number: 1,
        started_by: None,
        performer: None,
        status,
        start_time: None,
        end_time: None,
    }
}

pub(crate) fn open(execution: &TaskExecution, work: Work) -> OpenTask<'_> {
    OpenTask {
        execution,
        work,
        commits: Commits::NotToEhr,
    }
}

pub(crate) const HELD_IN: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

pub(crate) fn cdr() -> FixtureCdr {
    FixtureCdr::from_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ferrotask-testkit/fixtures/cdr"),
    )
    .unwrap()
}

pub(crate) fn now() -> ZonedDateTime {
    "2027-01-04T12:00:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .in_tz("UTC")
        .unwrap()
}

/// A task execution with every optional field absent, numbered 1: a case
/// sets the fields it reads on it with `..blank_task()`.
pub(crate) fn blank_task() -> TaskExecution {
    TaskExecution {
        uid: uid(0),
        plan_execution: uid(0),
        item_id: String::new(),
        execution_number: 1,
        iteration: None,
        parent: None,
        retry_of: None,
        discretionary: false,
        focus: None,
        ehr_id: None,
        state: TaskState::Planned,
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        owner: None,
        business_status: None,
        priority: None,
        priority_pinned: None,
        correlation_id: None,
        dispatch_refusal: None,
        entries: None,
        reported_entries: None,
        decision_result: None,
        started_execution: None,
    }
}

/// A required performable task `id` as canonical JSON.
#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
pub(crate) fn performable(id: &str) -> serde_json::Value {
    serde_json::json!({
        "_type": "PERFORMABLE_TASK",
        "id": id,
        "archetype_node_id": "id2",
        "name": {"_type": "DV_TEXT", "value": "A task"},
        "required": true
    })
}

/// An event as its canonical JSON, the form a case reads its attributes in.
#[expect(
    clippy::disallowed_types,
    reason = "a history event is canonical JSON on the wire"
)]
pub(crate) fn json(event: &ferrotask_engine::history::Pending) -> serde_json::Value {
    serde_json::to_value(event.event()).unwrap()
}

/// The `uid` value of `id`.
#[expect(
    clippy::disallowed_types,
    reason = "a history event is canonical JSON on the wire"
)]
pub(crate) fn uid_json(id: &HierObjectId) -> serde_json::Value {
    serde_json::to_value(id).unwrap()
}

/// The task transitions among `events`, as (task, verb, state entered).
pub(crate) fn transitions(
    events: &[ferrotask_engine::history::Pending],
) -> Vec<(HierObjectId, TaskTransition, TaskState)> {
    events
        .iter()
        .filter_map(|event| match event.event() {
            ExecutionEvent::TaskTransitionEvent(event) => Some((
                event.target.clone().unwrap(),
                event.transition.clone(),
                TaskState::from_wire(event.change.as_deref().unwrap()["state"].as_str().unwrap()),
            )),
            _ => None,
        })
        .collect()
}

/// The status changes among `events`, as (record, status entered).
pub(crate) fn statuses(
    events: &[ferrotask_engine::history::Pending],
) -> Vec<(HierObjectId, ExecutionStatus)> {
    events
        .iter()
        .filter_map(|event| {
            let target = ferrotask_engine::history::read::target(event.event())?;
            let status = ferrotask_engine::history::read::change(event.event())?.get("status")?;
            Some((target.clone(), ExecutionStatus::from_wire(status.as_str()?)))
        })
        .collect()
}
