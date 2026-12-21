// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reads and moves of the operations pages.
//!
//! Over the operator API and the REST API: the executions, one execution
//! and its history, their counts, the queues with their waiting commit
//! points, the counts of each of the last days, and the retry or decision
//! an operator takes on a waiting point.

use ferrotask_operator_api::execution::{ExecutionCounts, ExecutionPage, WorkPlanExecution};
use ferrotask_operator_api::governance::{CommitPointPage, DailyCounts, QueueReport, WaitingState};
use ferrotask_operator_api::halt::PointDecision;
use ferrotask_operator_api::history::HistoryPage;
use ferrotask_operator_api::paths::{OPERATOR, REST};
use ferrotask_operator_api::sort::{ExecutionKey, Sort};
use http::Method;
use uuid::Uuid;

use super::{AccessToken, Call, CallError, Ferrotask, MAX_FETCH};

/// Which executions a listing asks for.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExecutionFilter<'a> {
    /// The statuses it keeps, every status when empty.
    pub statuses: &'a [&'a str],
    /// Whether it keeps only the executions that need attention.
    pub attention: bool,
}

impl Ferrotask {
    /// One page of the work plan executions `filter` names, in `sort`'s
    /// order, `fetch` at most, after the place `continuation` names.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn executions(
        &self,
        token: &AccessToken,
        filter: ExecutionFilter<'_>,
        sort: Sort<ExecutionKey>,
        (fetch, continuation): (u32, Option<&str>),
    ) -> Result<ExecutionPage, CallError> {
        let query = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            for status in filter.statuses {
                query.append_pair("status", status);
            }
            if filter.attention {
                query.append_pair("attention", "true");
            }
            query.extend_pairs(sort.pairs());
            query.append_pair("fetch", &fetch.clamp(1, MAX_FETCH).to_string());
            if let Some(continuation) = continuation {
                query.append_pair("continuation", continuation);
            }
            query.finish()
        };
        let route = format!("{OPERATOR}/work_plan_execution?{query}");
        self.read(token, &route).await
    }

    /// The work plan execution `uid` with its plan and item executions,
    /// proposals and holds.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn execution(
        &self,
        token: &AccessToken,
        uid: Uuid,
    ) -> Result<WorkPlanExecution, CallError> {
        self.read(token, &format!("{OPERATOR}/work_plan_execution/{uid}"))
            .await
    }

    /// The events of the execution `uid` from `offset`, `fetch` at most, in
    /// sequence order.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn history(
        &self,
        token: &AccessToken,
        uid: Uuid,
        (offset, fetch): (u32, u32),
    ) -> Result<HistoryPage, CallError> {
        self.read(
            token,
            &format!("{OPERATOR}/work_plan_execution/{uid}/history?offset={offset}&fetch={fetch}"),
        )
        .await
    }

    /// The counts the executions list leads with, which name no execution.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn execution_counts(
        &self,
        token: &AccessToken,
    ) -> Result<ExecutionCounts, CallError> {
        self.read(token, &format!("{OPERATOR}/execution_count"))
            .await
    }

    /// The lanes' queues: the commit points, dispatch, deliveries, the
    /// journal's outbox and the scheduler.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn queues(&self, token: &AccessToken) -> Result<QueueReport, CallError> {
        self.read(token, &format!("{OPERATOR}/queue")).await
    }

    /// The commit points waiting in `state`, from `offset`, `fetch` at
    /// most.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn commit_points(
        &self,
        token: &AccessToken,
        state: WaitingState,
        (offset, fetch): (u32, u32),
    ) -> Result<CommitPointPage, CallError> {
        let state = state.as_str();
        self.read(
            token,
            &format!("{OPERATOR}/commit_point?state={state}&offset={offset}&fetch={fetch}"),
        )
        .await
    }

    /// Makes the commit point `commit_id` in `commit pending` due now.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn retry_pending(
        &self,
        token: &AccessToken,
        commit_id: Uuid,
    ) -> Result<(), CallError> {
        self.send(
            token,
            Call::change(
                Method::POST,
                &format!("{REST}/pending_commit/{commit_id}/retry"),
                None,
            ),
        )
        .await
        .map(drop)
    }

    /// Releases or discards the held commit point `commit_id` as `decision`
    /// says, with its reason.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call, [`CallError::Unreadable`]
    /// when the decision does not encode.
    pub async fn decide_held(
        &self,
        token: &AccessToken,
        commit_id: Uuid,
        decision: &PointDecision,
    ) -> Result<(), CallError> {
        let body = serde_json::to_vec(decision).map_err(|_unencoded| CallError::Unreadable)?;
        self.send(
            token,
            Call::change(
                Method::POST,
                &format!("{REST}/held_commit/{commit_id}/decision"),
                Some(body),
            ),
        )
        .await
        .map(drop)
    }

    /// What happened on each of the last `days` days, today included.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn daily_counts(
        &self,
        token: &AccessToken,
        days: u16,
    ) -> Result<DailyCounts, CallError> {
        self.read(token, &format!("{OPERATOR}/daily_count?days={days}"))
            .await
    }
}
