// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Queues page's props.
//!
//! The lanes' depths, the scheduler, and the commit points waiting in
//! `commit pending` or `held`, each with the CDR status, the typed refusal
//! class and the request id of its last attempt, never an error body (`docs/architecture.md` sections 9.1 and 12).

use ferrotask_operator_api::governance::{CommitPointPage, QueueReport, WaitingState};
use serde::Serialize;

use crate::views::overview::Queues;
use crate::views::part::Part;

/// One commit point that waits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    /// Its id.
    pub id: String,
    /// The execution it came from, `None` for a point of a module's score.
    pub execution: Option<String>,
    /// The decision record it came from, `None` for a point of a plan.
    pub decision: Option<String>,
    /// The template of the composition it commits.
    pub template: String,
    /// The attempts that reached an outcome.
    pub attempts: i32,
    /// The CDR's status on its last attempt.
    pub cdr_status: Option<i16>,
    /// The typed refusal class of its last attempt.
    pub refusal: Option<String>,
    /// The request id its last attempt sent.
    pub request: Option<String>,
    /// When the commit lane attempts it next, RFC 3339.
    pub next: Option<String>,
}

/// The points of a page.
#[must_use]
pub fn points(page: CommitPointPage) -> Vec<Point> {
    page.commit_points
        .into_iter()
        .map(|point| Point {
            id: point.commit_id,
            execution: point.execution,
            decision: point.decision,
            template: point.template_id,
            attempts: point.attempts,
            cdr_status: point.cdr_status,
            refusal: point.refusal_class,
            request: point.request_id,
            next: point.next_attempt,
        })
        .collect()
}

/// The scheduler and the lanes beside the commit points.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// When the depths were read, RFC 3339.
    pub measured: String,
    /// The depths.
    pub queues: Queues,
    /// The earliest next attempt of a waiting point, RFC 3339.
    pub next_attempt: Option<String>,
    /// Timers claimed and not yet fired.
    pub firing: i64,
    /// Available tasks dispatch holds until a setting or a value changes.
    pub dispatch_held: i64,
    /// Cancellations owed to a dispatch's target.
    pub cancellations_owed: i64,
}

impl From<QueueReport> for Report {
    fn from(report: QueueReport) -> Self {
        Self {
            measured: report.measured_at.clone(),
            next_attempt: report.commit_points.next_attempt.clone(),
            firing: report.scheduler.firing,
            dispatch_held: report.dispatch.held,
            cancellations_owed: report.dispatch.cancellations_owed,
            queues: Queues::from(report),
        }
    }
}

/// The Queues page on the tab of one waiting state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    /// The waiting state the tab lists.
    pub tab: WaitingState,
    /// The lanes and the scheduler.
    pub report: Part<Report>,
    /// The points of the tab.
    pub points: Part<Vec<Point>>,
}
