// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The props of an execution's pages: the execution with its banner and
//! records, and its history.
//!
//! Of each record the pages show the members `docs/architecture.md`
//! section 12 lists: of an item its definition item, the uids that link the
//! records, its state, `execution_number`, `iteration`, `chosen_branch`,
//! `added_items`, `priority` and times; of a proposal its `kind`,
//! `transition`, `state` and times; of a hold its `cause`, `outcome`,
//! `state` and times, each by the item it targets. The subject, EHR,
//! encounter, owner, performer, entries and every context value have no
//! member here, and an event names no actor and no payload (GDPR Art
//! 5(1)(c), 25(2)).

use std::collections::BTreeMap;

use ferrotask_operator_api::execution::{
    Hold, ItemExecution, ItemKind, Proposal, TaskPlanExecution, WorkPlanExecution,
};
use ferrotask_operator_api::history::{EventClass, HistoryEvent};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::views::part::Part;

/// The states of an item whose work is open (PROC 2.0.0 draft, "Task
/// lifecycle"): available, underway or suspended.
const OPEN: [&str; 3] = ["available", "underway", "suspended"];

/// What the banner of an execution's page names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Alarm {
    /// The execution itself failed.
    ExecutionFailed,
    /// An open item is past its due time.
    Overdue {
        /// The item, by its definition item.
        item: String,
        /// Its `execution_number`.
        number: i32,
        /// Its state.
        state: String,
        /// When it was due, RFC 3339.
        due: String,
        /// When it started, RFC 3339, if it did.
        started: Option<String>,
    },
    /// An item failed and no retry answers it.
    Failed {
        /// The item, by its definition item.
        item: String,
        /// Its `execution_number`.
        number: i32,
        /// When it ended, RFC 3339.
        ended: Option<String>,
    },
    /// The document of a task is not in the record yet.
    DocumentWaits {
        /// The task, by its definition item; `None` for a document of the
        /// execution itself.
        item: Option<String>,
        /// The task's `execution_number`.
        number: Option<i32>,
    },
}

/// One plan execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRecord {
    /// Its uid.
    pub uid: String,
    /// The plan of the definition it runs.
    pub plan_id: String,
    /// Its `execution_number`.
    pub number: i32,
    /// Its status.
    pub status: String,
    /// When it started, RFC 3339.
    pub start: Option<String>,
    /// When it ended, RFC 3339.
    pub end: Option<String>,
    /// The item executions it holds.
    pub items: usize,
}

/// One group or task execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemRecord {
    /// Its uid.
    pub uid: String,
    /// `group` or `task`.
    pub kind: &'static str,
    /// The definition item it executes.
    pub item_id: String,
    /// The uid of its plan execution.
    pub plan: String,
    /// Its `execution_number`.
    pub number: i32,
    /// Its iteration of a repeat.
    pub iteration: Option<i32>,
    /// Its state.
    pub state: String,
    /// When it became available, RFC 3339.
    pub available: Option<String>,
    /// Its earliest start, RFC 3339.
    pub earliest: Option<String>,
    /// Its due time, RFC 3339.
    pub due: Option<String>,
    /// When it started, RFC 3339.
    pub start: Option<String>,
    /// When it ended, RFC 3339.
    pub end: Option<String>,
    /// Its priority's code.
    pub priority: Option<String>,
    /// The branch a choice took.
    pub branch: Option<String>,
    /// The items it added.
    pub added: Vec<String>,
    /// Whether it is open past its due time.
    pub overdue: bool,
    /// Whether its document is not in the record yet.
    pub document_waits: bool,
}

/// One proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposed {
    /// Its uid.
    pub uid: String,
    /// Its `kind`.
    pub kind: String,
    /// The item it targets, by its definition item.
    pub target: String,
    /// The transition it proposes.
    pub transition: Option<String>,
    /// Its state.
    pub state: String,
    /// When it was proposed, RFC 3339.
    pub created: String,
    /// When it was decided, RFC 3339.
    pub decided: Option<String>,
}

/// One hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    /// Its uid.
    pub uid: String,
    /// The task it holds, by its definition item.
    pub target: String,
    /// Its `cause`.
    pub cause: String,
    /// Its `outcome`.
    pub outcome: String,
    /// Its state.
    pub state: String,
    /// Until when it holds, RFC 3339.
    pub until: Option<String>,
    /// When it was set, RFC 3339.
    pub created: String,
    /// When it ended, RFC 3339.
    pub ended: Option<String>,
}

/// One work plan execution with its records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Execution {
    /// Its uid.
    pub uid: String,
    /// The `DEFINITION_ID` of the work plan it runs.
    pub definition: String,
    /// Its status.
    pub status: String,
    /// When it was created, RFC 3339.
    pub created: String,
    /// When it was activated, RFC 3339.
    pub activated: Option<String>,
    /// Its timeline origin, RFC 3339.
    pub origin: Option<String>,
    /// When it ended, RFC 3339.
    pub ended: Option<String>,
    /// The execution it replaces.
    pub replaces: Option<String>,
    /// The execution that replaced it.
    pub replaced_by: Option<String>,
    /// What the banner names, the execution's failure first.
    pub alarms: Vec<Alarm>,
    /// Its plan executions.
    pub plans: Vec<PlanRecord>,
    /// Its group and task executions.
    pub items: Vec<ItemRecord>,
    /// Its proposals.
    pub proposals: Vec<Proposed>,
    /// Its holds.
    pub holds: Vec<Held>,
}

/// Whether the instant `at` lies before `now`; an instant that does not
/// read is not.
fn before(at: &str, now: Timestamp) -> bool {
    // NOTE: no specification governs this: our own design; a due time the server writes is RFC 3339, so one that does not read marks nothing.
    at.parse::<Timestamp>().is_ok_and(|at| at < now)
}

/// The names the records go by: an item execution by its definition item,
/// a plan execution by its plan, the execution itself as `execution`.
#[must_use]
pub fn names(execution: &WorkPlanExecution) -> BTreeMap<String, String> {
    let mut names = BTreeMap::from([(execution.uid.clone(), String::from("execution"))]);
    for plan in &execution.plans {
        names.insert(plan.uid.clone(), plan.plan_id.clone());
    }
    for item in &execution.items {
        names.insert(item.uid.clone(), item.item_id.clone());
    }
    names
}

/// The name of the record `uid`, or `uid` itself when no record has it.
fn named(names: &BTreeMap<String, String>, uid: &str) -> String {
    names.get(uid).cloned().unwrap_or_else(|| uid.to_owned())
}

/// The view of a plan execution and the count of its items.
fn plan(plan: TaskPlanExecution, items: &[ItemExecution]) -> PlanRecord {
    PlanRecord {
        items: items
            .iter()
            .filter(|item| item.plan_execution == plan.uid)
            .count(),
        uid: plan.uid,
        plan_id: plan.plan_id,
        number: plan.execution_number,
        status: plan.status,
        start: plan.start_time,
        end: plan.end_time,
    }
}

/// The view of an item execution at `now`.
fn item(item: ItemExecution, now: Timestamp) -> ItemRecord {
    let overdue = OPEN.contains(&item.state.as_str())
        && item.due_time.as_deref().is_some_and(|due| before(due, now));
    ItemRecord {
        uid: item.uid,
        kind: match item.kind {
            ItemKind::GroupExecution => "group",
            ItemKind::TaskExecution => "task",
        },
        item_id: item.item_id,
        plan: item.plan_execution,
        number: item.execution_number,
        iteration: item.iteration,
        state: item.state,
        available: item.available_time,
        earliest: item.earliest_start,
        due: item.due_time,
        start: item.start_time,
        end: item.end_time,
        priority: item.priority.map(|priority| priority.code),
        branch: item.chosen_branch,
        added: item.added_items,
        overdue,
        document_waits: item.document_waits,
    }
}

/// What the banner names: the execution's failure, each open item past its
/// due time, each failed item no retry answers, and each document that is
/// not in the record yet.
fn alarms(execution: &WorkPlanExecution, items: &[ItemRecord]) -> Vec<Alarm> {
    let retried: Vec<&str> = execution
        .items
        .iter()
        .filter_map(|item| item.retry_of.as_deref())
        .collect();
    let failed = (execution.status == "failed").then_some(Alarm::ExecutionFailed);
    let overdue = items
        .iter()
        .filter(|item| item.overdue)
        .map(|item| Alarm::Overdue {
            item: item.item_id.clone(),
            number: item.number,
            state: item.state.clone(),
            due: item.due.clone().unwrap_or_default(),
            started: item.start.clone(),
        });
    let unanswered = items
        .iter()
        .filter(|item| item.state == "failed" && !retried.contains(&item.uid.as_str()))
        .map(|item| Alarm::Failed {
            item: item.item_id.clone(),
            number: item.number,
            ended: item.end.clone(),
        });
    let documents =
        items
            .iter()
            .filter(|item| item.document_waits)
            .map(|item| Alarm::DocumentWaits {
                item: Some(item.item_id.clone()),
                number: Some(item.number),
            });
    let own = (execution.document_waits && items.iter().all(|item| !item.document_waits))
        .then_some(Alarm::DocumentWaits {
            item: None,
            number: None,
        });
    failed
        .into_iter()
        .chain(overdue)
        .chain(unanswered)
        .chain(documents)
        .chain(own)
        .collect()
}

impl Execution {
    /// The view of `execution` at `now`.
    #[must_use]
    pub fn at(execution: WorkPlanExecution, now: Timestamp) -> Self {
        let names = names(&execution);
        let items: Vec<ItemRecord> = execution
            .items
            .iter()
            .cloned()
            .map(|executed| item(executed, now))
            .collect();
        let alarms = alarms(&execution, &items);
        let plans = execution
            .plans
            .into_iter()
            .map(|executed| plan(executed, &execution.items))
            .collect();
        let proposals = execution
            .proposals
            .into_iter()
            .map(|proposal: Proposal| Proposed {
                target: named(&names, &proposal.target),
                uid: proposal.uid,
                kind: proposal.kind,
                transition: proposal.transition,
                state: proposal.state,
                created: proposal.created_time,
                decided: proposal.decided_time,
            })
            .collect();
        let holds = execution
            .holds
            .into_iter()
            .map(|hold: Hold| Held {
                target: named(&names, &hold.task_execution),
                uid: hold.uid,
                cause: hold.cause,
                outcome: hold.outcome,
                state: hold.state,
                until: hold.hold_until,
                created: hold.created_time,
                ended: hold.ended_time,
            })
            .collect();
        Self {
            uid: execution.uid,
            definition: execution.definition,
            status: execution.status,
            created: execution.created_time,
            activated: execution.activation_time,
            origin: execution.timeline_origin,
            ended: execution.termination_time,
            replaces: execution.replaces,
            replaced_by: execution.replaced_by,
            alarms,
            plans,
            items,
            proposals,
            holds,
        }
    }
}

/// One event of an execution's history: no actor and no payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    /// Its `sequence`.
    pub sequence: i64,
    /// Its class, as the draft names it.
    pub class: &'static str,
    /// Its verb.
    pub verb: Option<String>,
    /// When it took effect, RFC 3339.
    pub time: Option<String>,
    /// The record it moved, by its name.
    pub target: Option<String>,
    /// The state it moved the record to.
    pub state: Option<String>,
    /// Its `EVENT_SOURCE`.
    pub source: Option<String>,
    /// Whether it is sealed under an erased subject's key.
    pub erased: bool,
}

/// The events of `page`, each record named as `names` names it.
#[must_use]
pub fn events(page: Vec<HistoryEvent>, names: &BTreeMap<String, String>) -> Vec<Event> {
    page.into_iter()
        .map(|event| Event {
            sequence: event.sequence,
            class: match event.class {
                EventClass::RecordEvent => "RECORD_EVENT",
                EventClass::TaskTransitionEvent => "TASK_TRANSITION_EVENT",
                EventClass::AllocationEvent => "ALLOCATION_EVENT",
                EventClass::DispatchEvent => "DISPATCH_EVENT",
                EventClass::DecisionEvent => "DECISION_EVENT",
                EventClass::OccurrenceEvent => "OCCURRENCE_EVENT",
            },
            verb: event.verb,
            time: event.time,
            target: event.target.map(|uid| named(names, &uid)),
            state: event.state,
            source: event.source,
            erased: event.erased,
        })
        .collect()
}

/// A page of an execution's events and whether more follow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Events {
    /// The events, in sequence order.
    pub rows: Vec<Event>,
    /// The zero-based page.
    pub page: u32,
    /// The rows of a page.
    pub size: u32,
    /// Whether more events follow.
    pub more: bool,
}

/// The records tab of an execution's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecordsTab {
    /// The group and task executions.
    Items,
    /// The plan executions.
    Plans,
    /// The proposals.
    Proposals,
    /// The holds.
    Holds,
}

/// An execution's page: the execution and its first events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    /// The execution.
    pub execution: Part<Execution>,
    /// Its events.
    pub history: Part<Events>,
}

impl Events {
    /// The page `page` of `read`, the events a page of `size` shows, each
    /// record named as `names` names it; `read` holds one event more than a
    /// page when more follow.
    #[must_use]
    pub fn of(
        read: Vec<HistoryEvent>,
        names: &BTreeMap<String, String>,
        (page, size): (u32, u32),
    ) -> Self {
        let shown = usize::try_from(size).unwrap_or(usize::MAX);
        let more = read.len() > shown;
        let mut rows = events(read, names);
        rows.truncate(shown);
        Self {
            rows,
            page,
            size,
            more,
        }
    }
}
