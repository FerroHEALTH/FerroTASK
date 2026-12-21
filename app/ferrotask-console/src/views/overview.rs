// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Overview's props, each read on its own.
//!
//! The execution counts, the executions that need attention, the queues and
//! the counts of each of the last days are read apart, so one that fails is
//! drawn as its failure beside the others. An execution is shown by its
//! uid, the work plan it runs, its status, when it was created and what it
//! needs attention for, never by its subject (`docs/architecture.md`
//! section 12).

use ferrotask_operator_api::execution::ExecutionCounts;
use ferrotask_operator_api::governance::{DailyCounts, QueueReport};
use serde::Serialize;

use crate::views::executions::Execution;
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
    /// The open tasks of the active executions.
    pub open_tasks: i64,
    /// The open tasks offered and not claimed.
    pub unclaimed_tasks: i64,
}

impl From<ExecutionCounts> for Counts {
    fn from(counts: ExecutionCounts) -> Self {
        Self {
            active: counts.active,
            attention: counts.attention,
            ended: counts.ended,
            open_tasks: counts.open_tasks,
            unclaimed_tasks: counts.unclaimed_tasks,
        }
    }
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

/// What happened on one day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Day {
    /// The calendar day, `YYYY-MM-DD`.
    pub date: String,
    /// The executions created.
    pub started: i64,
    /// The commit points committed.
    pub committed: i64,
    /// The cards issued.
    pub cards: i64,
    /// The cards accepted.
    pub accepted: i64,
}

/// The counts of each of the last days, oldest first, today last.
#[must_use]
pub fn days(counts: DailyCounts) -> Vec<Day> {
    counts
        .days
        .into_iter()
        .map(|day| Day {
            date: day.day,
            started: day.started,
            committed: day.committed,
            cards: day.cards,
            accepted: day.accepted,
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
    /// The counts of each day of the period.
    pub days: Part<Vec<Day>>,
    /// The days of the period the chart shows.
    pub period: u16,
}
