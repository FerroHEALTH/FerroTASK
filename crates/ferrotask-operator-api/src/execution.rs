// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the operator API answers about work plan executions
//! (`docs/architecture.md` section 12).
//!
//! Each record carries its definition, the uids that link the records, its
//! `status` or `state`, `execution_number`, `iteration`, `chosen_branch`,
//! `added_items`, `priority` and times, under the PROC 2.0.0 draft's
//! attribute names ("Execution records"); a `PROPOSAL` carries its `kind`,
//! `transition`, `state` and times, and a `HOLD` its `cause`, `outcome`,
//! `state` and times, each with the uids that link it to its target.
//! `subject`, `ehr_id`, `encounter`, `based_on`, `focus`, `owner`,
//! `performer`, `business_status`, `entries`, `reported_entries`,
//! `decision_result`, every `CONTEXT_VALUE` and a proposal's `source`,
//! `branch_id`, `priority`, `arguments`, `basis`, `results` and
//! `decided_by` have no member here (GDPR Art 5(1)(c) and 25(2)). A uid is
//! the record's own FerroTASK uid, and an instant is the draft's ISO 8601
//! text.

use serde::{Deserialize, Serialize};

/// The values of `EXECUTION_STATUS`, by which `list_executions` filters
/// and sorts.
// NOTE: PROC 2.0.0 draft, "WORK_PLAN_EXECUTION class", `status`: the values of `EXECUTION_STATUS`.
pub const STATUSES: [&str; 8] = [
    "planned",
    "active",
    "suspended",
    "completed",
    "cancelled",
    "abandoned",
    "failed",
    "entered_in_error",
];

/// The terminal values of `EXECUTION_STATUS`, those of an execution that
/// has ended.
// NOTE: PROC 2.0.0 draft, "EXECUTION_STATUS enumeration": the last five values are terminal.
pub const TERMINAL: [&str; 5] = [
    "completed",
    "cancelled",
    "abandoned",
    "failed",
    "entered_in_error",
];

/// One page of the work plan executions the operator lists, in the order
/// its sort names.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionPage {
    /// The executions of the page.
    pub executions: Vec<ExecutionSummary>,
    /// The opaque place the next page starts after, absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
}

/// One work plan execution of a listing.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionSummary {
    /// The execution's uid.
    pub uid: String,
    /// The `DEFINITION_ID` it runs.
    pub definition: String,
    /// Its `status`.
    pub status: String,
    /// When it was created.
    pub created_time: String,
    /// What it needs attention for, absent while it needs none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<Attention>,
}

/// What a work plan execution needs attention for: the first of its
/// conditions in the order of [`AttentionCondition`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Attention {
    /// The condition.
    pub condition: AttentionCondition,
    /// Since when the condition holds, RFC 3339 in UTC, where the store
    /// records it: the creation of the oldest commit point waiting, the
    /// refusal of the callback, or the due instant of the oldest overdue timer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// The code the refused callback was answered with, for that condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    /// The task the condition is about, where it is about one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<AttentionTask>,
}

/// What a work plan execution needs attention for, in the order a listing picks
/// the first that holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionCondition {
    /// A commit point of it is `held` until an operator decides it.
    CommitHeld,
    /// A commit point of it is in `commit pending`.
    CommitPending,
    /// A task of it is `failed` and no retry answers it.
    TaskFailed,
    /// A callback that would have ended the wait of a task was refused.
    CallbackRefused,
    /// A timer of it is overdue.
    TimerOverdue,
    /// A `PROPOSAL` of it is `pending`.
    ProposalPending,
}

impl AttentionCondition {
    /// Every condition, in the order a listing picks the first that holds.
    pub const ALL: [Self; 6] = [
        Self::CommitHeld,
        Self::CommitPending,
        Self::TaskFailed,
        Self::CallbackRefused,
        Self::TimerOverdue,
        Self::ProposalPending,
    ];

    /// Returns the name the operator API gives the condition.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CommitHeld => "commit_held",
            Self::CommitPending => "commit_pending",
            Self::TaskFailed => "task_failed",
            Self::CallbackRefused => "callback_refused",
            Self::TimerOverdue => "timer_overdue",
            Self::ProposalPending => "proposal_pending",
        }
    }
}

/// The task a work plan execution needs attention for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AttentionTask {
    /// The plan item it executes.
    pub item_id: String,
    /// The item's `name` in the work plan definition.
    pub name: String,
    /// When it is due, RFC 3339 in UTC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_time: Option<String>,
}

/// The counts of work plan executions the operator's list leads with,
/// read at one instant by the database clock; it names no execution.
///
/// An execution needs attention while a point it commits is `held` or in
/// `commit pending`, or, while it has not ended, a timer of it is overdue,
/// one of its items is `failed` and not retried, or a proposal of it is
/// `pending`. An execution whose subject was erased is not counted.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionCounts {
    /// The instant of the reading, RFC 3339 in UTC.
    pub measured_at: String,
    /// The executions in `active`.
    pub active: i64,
    /// The executions that need attention.
    pub attention: i64,
    /// The executions whose status became terminal at or after
    /// [`ExecutionCounts::ended_since`].
    pub ended: i64,
    /// The instant the ended count starts at, RFC 3339 in UTC.
    pub ended_since: String,
    /// The open tasks of the executions in `active`: the task executions in
    /// `available`, `underway` or `suspended`.
    pub open_tasks: i64,
    /// The open tasks in `available` with no owner: offered, not claimed.
    pub unclaimed_tasks: i64,
}

/// One `WORK_PLAN_EXECUTION` with the records of its task plans and items.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkPlanExecution {
    /// The execution's uid.
    pub uid: String,
    /// The `DEFINITION_ID` it runs.
    pub definition: String,
    /// The execution it replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// The execution that replaced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<String>,
    /// Its `status`.
    pub status: String,
    /// When it was created.
    pub created_time: String,
    /// When it was activated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_time: Option<String>,
    /// The origin of its timeline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_origin: Option<String>,
    /// When it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub termination_time: Option<String>,
    /// Whether a document of it is not in the record yet: a commit point of
    /// it is `held` or in `commit pending`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub document_waits: bool,
    /// Its task plan executions, in plan and execution number order.
    pub plans: Vec<TaskPlanExecution>,
    /// Its group and task executions, in plan execution, item and execution
    /// number order.
    pub items: Vec<ItemExecution>,
    /// Its `PROPOSAL`s, in creation order.
    pub proposals: Vec<Proposal>,
    /// Its `HOLD`s, in creation order.
    pub holds: Vec<Hold>,
}

/// One `TASK_PLAN_EXECUTION`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPlanExecution {
    /// The record's uid.
    pub uid: String,
    /// The work plan execution it belongs to.
    pub work_plan_execution: String,
    /// The task plan it executes.
    pub plan_id: String,
    /// Its execution number.
    pub execution_number: i32,
    /// The sub-plan or hand-off task execution that started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    /// Its `status`.
    pub status: String,
    /// When it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
    /// When it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_time: Option<String>,
}

/// Whether an item execution is a `GROUP_EXECUTION` or a `TASK_EXECUTION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ItemKind {
    /// A `GROUP_EXECUTION`.
    GroupExecution,
    /// A `TASK_EXECUTION`.
    TaskExecution,
}

/// One `GROUP_EXECUTION` or `TASK_EXECUTION`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ItemExecution {
    /// Which of the two it is.
    pub kind: ItemKind,
    /// The record's uid.
    pub uid: String,
    /// The task plan execution it sits in.
    pub plan_execution: String,
    /// The plan item it executes.
    pub item_id: String,
    /// Its execution number.
    pub execution_number: i32,
    /// Its iteration of a repeat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iteration: Option<i32>,
    /// The group execution it sits under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The item execution it retries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_of: Option<String>,
    /// The work plan execution a hand-off task started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_execution: Option<String>,
    /// Its `state`.
    pub state: String,
    /// When it became available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_time: Option<String>,
    /// The earliest instant it may start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest_start: Option<String>,
    /// When it is due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_time: Option<String>,
    /// When it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
    /// When it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_time: Option<String>,
    /// A task's `priority`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Code>,
    /// A choice group's chosen branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_branch: Option<String>,
    /// The discretionary items added to a group.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_items: Vec<String>,
    /// Whether the document of a task is not in the record yet: a commit
    /// point of it is `held` or in `commit pending`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub document_waits: bool,
}

/// A code in a terminology, such as a task's priority.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    /// The terminology's id.
    pub terminology: String,
    /// The code.
    pub code: String,
}

/// One `PROPOSAL`: an engine move derived from patient data that waits for
/// a person's confirmation.
// NOTE: PROC 2.0.0 draft, "PROPOSAL class": `basis`, `results`, `arguments`, `priority` and `branch_id` carry what the patient data gave, so only the move's kind, verb, state and times are served.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    /// The proposal's uid.
    pub uid: String,
    /// The work plan execution it belongs to.
    pub work_plan_execution: String,
    /// The item execution or task plan execution the move applies to.
    pub target: String,
    /// Its `PROPOSAL_KIND`.
    pub kind: String,
    /// For a move of a task, the `TASK_TRANSITION` it would apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<String>,
    /// Its `PROPOSAL_STATE`.
    pub state: String,
    /// When the engine made it.
    pub created_time: String,
    /// When it left `pending`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_time: Option<String>,
}

/// One `HOLD`: the hold on a person's underway or suspended task that an
/// interrupting scope end asked to cancel.
// NOTE: PROC 2.0.0 draft, "HOLD class": every attribute of a hold is a workflow fact, so each is served.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hold {
    /// The hold's uid.
    pub uid: String,
    /// The work plan execution it belongs to.
    pub work_plan_execution: String,
    /// The held task execution.
    pub task_execution: String,
    /// Its `HOLD_CAUSE`.
    pub cause: String,
    /// The `TASK_TRANSITION` applied when it ends.
    pub outcome: String,
    /// When it ends by itself.
    #[expect(
        clippy::struct_field_names,
        reason = "the draft names the attribute `hold_until`"
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_until: Option<String>,
    /// Its `HOLD_STATE`.
    pub state: String,
    /// When it was opened.
    pub created_time: String,
    /// When it left `open`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_time: Option<String>,
}
