// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator documents of the PROC 2.0.0 draft's execution records and
//! history events (`docs/architecture.md` section 12).
//!
//! Each function copies only the attributes section 12 lists, by name, so
//! an attribute it leaves out never reaches an operator document whatever
//! the record holds.

use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_operator_api::execution::{
    Attention, Code, ExecutionSummary, Hold, ItemExecution, ItemKind, Proposal, TaskPlanExecution,
    WorkPlanExecution,
};
use ferrotask_operator_api::history::{EventClass, HistoryEvent};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::{hold, item_execution, proposal};
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;

/// The text of an optional uid.
fn link(uid: Option<&HierObjectId>) -> Option<String> {
    uid.map(|uid| uid.value().to_owned())
}

/// The text of an optional instant.
fn instant(time: Option<&Iso8601DateTime>) -> Option<String> {
    time.map(|time| time.value.clone())
}

/// The listing entry of the work plan execution `record`, with what it
/// needs `attention` for.
#[must_use]
pub fn summary(
    record: &openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution,
    attention: Option<Attention>,
) -> ExecutionSummary {
    ExecutionSummary {
        uid: record.uid.value().to_owned(),
        definition: record.definition.value.clone(),
        status: record.status.as_str().to_owned(),
        created_time: record.created_time.value.clone(),
        attention,
    }
}

/// The document of the work plan execution `record` with its task plan
/// executions `plans`, item executions `items`, `proposals` and `holds`, and
/// the keys `waiting` of its commit points the CDR does not hold yet.
#[must_use]
pub fn execution<'a>(
    record: &openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution,
    plans: impl IntoIterator<
        Item = &'a openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution,
    >,
    items: impl IntoIterator<Item = &'a item_execution::ItemExecution>,
    proposals: impl IntoIterator<Item = &'a proposal::Proposal>,
    holds: impl IntoIterator<Item = &'a hold::Hold>,
    waiting: &[CommitKey],
) -> WorkPlanExecution {
    WorkPlanExecution {
        uid: record.uid.value().to_owned(),
        definition: record.definition.value.clone(),
        replaces: link(record.replaces.as_ref()),
        replaced_by: link(record.replaced_by.as_ref()),
        status: record.status.as_str().to_owned(),
        created_time: record.created_time.value.clone(),
        activation_time: instant(record.activation_time.as_deref()),
        timeline_origin: instant(record.timeline_origin.as_deref()),
        termination_time: instant(record.termination_time.as_deref()),
        plans: plans
            .into_iter()
            .map(|plan| TaskPlanExecution {
                uid: plan.uid.value().to_owned(),
                work_plan_execution: plan.work_plan_execution.value().to_owned(),
                plan_id: plan.plan_id.clone(),
                execution_number: plan.execution_number,
                started_by: link(plan.started_by.as_ref()),
                status: plan.status.as_str().to_owned(),
                start_time: instant(plan.start_time.as_deref()),
                end_time: instant(plan.end_time.as_deref()),
            })
            .collect(),
        document_waits: !waiting.is_empty(),
        items: items
            .into_iter()
            .map(|record| {
                let mut document = item(record);
                document.document_waits = waiting.iter().any(|key| {
                    key.path() == document.item_id
                        && i64::from(key.iteration()) == i64::from(document.execution_number)
                });
                document
            })
            .collect(),
        proposals: proposals.into_iter().map(proposed).collect(),
        holds: holds.into_iter().map(held).collect(),
    }
}

/// The document of the group or task execution `record`.
fn item(record: &item_execution::ItemExecution) -> ItemExecution {
    match record {
        item_execution::ItemExecution::GroupExecution(group) => ItemExecution {
            kind: ItemKind::GroupExecution,
            uid: group.uid.value().to_owned(),
            plan_execution: group.plan_execution.value().to_owned(),
            item_id: group.item_id.clone(),
            execution_number: group.execution_number,
            iteration: group.iteration,
            parent: link(group.parent.as_ref()),
            retry_of: link(group.retry_of.as_ref()),
            started_execution: None,
            state: group.state.as_str().to_owned(),
            available_time: instant(group.available_time.as_deref()),
            earliest_start: instant(group.earliest_start.as_deref()),
            due_time: instant(group.due_time.as_deref()),
            start_time: instant(group.start_time.as_deref()),
            end_time: instant(group.end_time.as_deref()),
            priority: None,
            chosen_branch: group.chosen_branch.clone(),
            added_items: group.added_items.clone().unwrap_or_default(),
            document_waits: false,
        },
        item_execution::ItemExecution::TaskExecution(task) => ItemExecution {
            kind: ItemKind::TaskExecution,
            uid: task.uid.value().to_owned(),
            plan_execution: task.plan_execution.value().to_owned(),
            item_id: task.item_id.clone(),
            execution_number: task.execution_number,
            iteration: task.iteration,
            parent: link(task.parent.as_ref()),
            retry_of: link(task.retry_of.as_ref()),
            started_execution: link(task.started_execution.as_ref()),
            state: task.state.as_str().to_owned(),
            available_time: instant(task.available_time.as_deref()),
            earliest_start: instant(task.earliest_start.as_deref()),
            due_time: instant(task.due_time.as_deref()),
            start_time: instant(task.start_time.as_deref()),
            end_time: instant(task.end_time.as_deref()),
            priority: task.priority.as_deref().map(|priority| Code {
                terminology: priority.terminology_id.clone(),
                code: priority.code_string.clone(),
            }),
            chosen_branch: None,
            added_items: Vec::new(),
            document_waits: false,
        },
    }
}

/// The document of the proposal `record`.
fn proposed(record: &proposal::Proposal) -> Proposal {
    Proposal {
        uid: record.uid.value().to_owned(),
        work_plan_execution: record.work_plan_execution.value().to_owned(),
        target: record.target.value().to_owned(),
        kind: record.kind.as_str().to_owned(),
        transition: record
            .transition
            .as_ref()
            .map(|verb| verb.as_str().to_owned()),
        state: record.state.as_str().to_owned(),
        created_time: record.created_time.value.clone(),
        decided_time: instant(record.decided_time.as_deref()),
    }
}

/// The document of the hold `record`.
fn held(record: &hold::Hold) -> Hold {
    Hold {
        uid: record.uid.value().to_owned(),
        work_plan_execution: record.work_plan_execution.value().to_owned(),
        task_execution: record.task_execution.value().to_owned(),
        cause: record.cause.as_str().to_owned(),
        outcome: record.outcome.as_str().to_owned(),
        hold_until: instant(record.hold_until.as_deref()),
        state: record.state.as_str().to_owned(),
        created_time: record.created_time.value.clone(),
        ended_time: instant(record.ended_time.as_deref()),
    }
}

/// The `state` or `status` the change `change` moves its record to.
#[expect(
    clippy::disallowed_types,
    reason = "an event's change is the draft's JSON object, read here at its seam"
)]
fn moved_to(change: Option<&serde_json::Value>) -> Option<String> {
    // NOTE: PROC 2.0.0 draft, "History model", rule 5: a change holds the record's new `state` or `status`, the one value of it a document carries.
    change
        .and_then(|change| change.get("state").or_else(|| change.get("status")))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

/// The class, verb, time, target, source and new state of `event`.
fn parts(
    event: &ExecutionEvent,
) -> (
    EventClass,
    Option<&str>,
    &Iso8601DateTime,
    Option<&HierObjectId>,
    &str,
    Option<String>,
) {
    macro_rules! common {
        ($event:expr, $class:expr, $verb:expr) => {
            (
                $class,
                $verb,
                &$event.time,
                $event.target.as_ref(),
                $event.source.as_str(),
                moved_to($event.change.as_deref()),
            )
        };
    }
    match event {
        ExecutionEvent::RecordEvent(event) => common!(event, EventClass::RecordEvent, None),
        ExecutionEvent::TaskTransitionEvent(event) => common!(
            event,
            EventClass::TaskTransitionEvent,
            Some(event.transition.as_str())
        ),
        ExecutionEvent::AllocationEvent(event) => common!(
            event,
            EventClass::AllocationEvent,
            Some(event.kind.as_str())
        ),
        ExecutionEvent::DispatchEvent(event) => {
            common!(event, EventClass::DispatchEvent, Some(event.kind.as_str()))
        }
        ExecutionEvent::DecisionEvent(event) => common!(event, EventClass::DecisionEvent, None),
        ExecutionEvent::OccurrenceEvent(event) => common!(
            event,
            EventClass::OccurrenceEvent,
            Some(event.kind.as_str())
        ),
    }
}

/// The document of the history event `event`.
#[must_use]
pub fn event(event: &ExecutionEvent, sequence: i64) -> HistoryEvent {
    let (class, verb, time, target, source, state) = parts(event);
    HistoryEvent {
        sequence,
        class,
        verb: verb.map(str::to_owned),
        time: Some(time.value.clone()),
        target: link(target),
        state,
        source: Some(source.to_owned()),
        erased: false,
    }
}

/// The document of the event of `class` at `sequence` sealed under an
/// erased subject's key.
#[must_use]
pub const fn erased(class: EventClass, sequence: i64) -> HistoryEvent {
    HistoryEvent {
        sequence,
        class,
        verb: None,
        time: None,
        target: None,
        state: None,
        source: None,
        erased: true,
    }
}

/// The class a history row's event kind names; `None` for a row that is no
/// execution event.
#[must_use]
pub fn class(kind: &str) -> Option<EventClass> {
    Some(match kind {
        "RECORD_EVENT" => EventClass::RecordEvent,
        "TASK_TRANSITION_EVENT" => EventClass::TaskTransitionEvent,
        "ALLOCATION_EVENT" => EventClass::AllocationEvent,
        "DISPATCH_EVENT" => EventClass::DispatchEvent,
        "DECISION_EVENT" => EventClass::DecisionEvent,
        "OCCURRENCE_EVENT" => EventClass::OccurrenceEvent,
        _ => return None,
    })
}
