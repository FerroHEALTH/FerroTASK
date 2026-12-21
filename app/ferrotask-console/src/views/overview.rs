// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Overview's props, each read on its own.
//!
//! The execution counts, the executions that need attention, the queues and
//! the acceptance rates are read apart, so one that fails is drawn as its
//! failure beside the others. An execution is shown by its uid, the work
//! plan it runs, its status and when it was created, never by its subject
//! (`docs/architecture.md` section 12).

use ferrotask_operator_api::execution::{ExecutionCounts, ExecutionPage};
use ferrotask_operator_api::governance::{QueueReport, RatePage};
use serde::Serialize;

use crate::views::part::Part;

/// The counts the Overview leads with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    /// The executions in `active`.
    pub active: i64,
    /// The executions that need attention.
    pub attention: i64,
    /// The executions that ended since the start of the UTC day.
    pub ended: i64,
}

impl From<ExecutionCounts> for Counts {
    fn from(counts: ExecutionCounts) -> Self {
        Self {
            active: counts.active,
            attention: counts.attention,
            ended: counts.ended,
        }
    }
}

/// One execution that needs attention.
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
}

/// The executions of a page, oldest first.
#[must_use]
pub fn executions(page: ExecutionPage) -> Vec<Execution> {
    page.executions
        .into_iter()
        .map(|execution| Execution {
            uid: execution.uid,
            definition: execution.definition,
            status: execution.status,
            created: execution.created_time,
        })
        .collect()
}

/// The lanes' queues.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Queues {
    /// Commit points in `intent`.
    pub intent: i64,
    /// Commit points in `commit pending`.
    pub commit_pending: i64,
    /// Commit points `held` by a halt.
    pub held: i64,
    /// Dispatches due.
    pub dispatch_due: i64,
    /// Dispatches open.
    pub dispatch_open: i64,
    /// Event deliveries failing.
    pub deliveries_failing: i64,
    /// Journal entries not yet published.
    pub journal_unpublished: i64,
    /// Timers armed.
    pub timers_armed: i64,
    /// Timers overdue.
    pub timers_overdue: i64,
    /// When the oldest overdue timer was due, as the server writes it.
    pub oldest_overdue: Option<String>,
}

impl From<QueueReport> for Queues {
    fn from(report: QueueReport) -> Self {
        Self {
            intent: report.commit_points.intent,
            commit_pending: report.commit_points.commit_pending,
            held: report.commit_points.held,
            dispatch_due: report.dispatch.due,
            dispatch_open: report.dispatch.open,
            deliveries_failing: report.deliveries.failing,
            journal_unpublished: report.journal.unpublished,
            timers_armed: report.scheduler.armed,
            timers_overdue: report.scheduler.overdue,
            oldest_overdue: report.scheduler.oldest_overdue,
        }
    }
}

/// The cards one decision module issued and the feedback they drew.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleCards {
    /// The complete identifier of the module.
    pub definition: String,
    /// The cards it issued.
    pub cards: i64,
    /// The cards accepted.
    pub accepted: i64,
    /// The cards overridden.
    pub overridden: i64,
}

/// The cards of every decision module, one entry per module.
#[must_use]
pub fn cards(page: RatePage) -> Vec<ModuleCards> {
    page.artefacts
        .into_iter()
        .map(|rate| ModuleCards {
            definition: rate.definition,
            cards: rate.cards,
            accepted: rate.accepted,
            overridden: rate.overridden,
        })
        .collect()
}

/// The Overview page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    /// The execution counts.
    pub counts: Part<Counts>,
    /// The oldest executions that need attention.
    pub attention: Part<Vec<Execution>>,
    /// The lanes' queues.
    pub queues: Part<Queues>,
    /// The cards of each decision module.
    pub cards: Part<Vec<ModuleCards>>,
}
