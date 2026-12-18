// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The calls of the operations area: executions, their history, the
//! deployments, the queues, the commit points, the rates and the operator
//! actions, each over the operator API.

use ferrotask_operator_api::execution::{ExecutionCounts, ExecutionPage, WorkPlanExecution};
use ferrotask_operator_api::governance::{
    ActionPage, CommitPointPage, DeploymentPage, QueueReport, RatePage,
};
use ferrotask_operator_api::history::HistoryPage;
use ferrotask_operator_api::paths::OPERATOR;
use ferrotask_operator_api::sort::{ActionKey, DeploymentKey, ExecutionKey, RateKey, Sort};

use super::{AccessToken, CallError, Ferrotask, MAX_FETCH, sorted, window};

impl Ferrotask {
    /// `list_executions`: one page of running executions in the order `sort`
    /// names, of the statuses `statuses` names (every status when empty),
    /// only those that need attention when `attention`, at most `fetch`,
    /// after `continuation`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no page.
    pub async fn executions(
        &self,
        token: &AccessToken,
        (statuses, attention): (&[&str], bool),
        sort: Sort<ExecutionKey>,
        fetch: u32,
        continuation: Option<&str>,
    ) -> Result<ExecutionPage, CallError> {
        let query = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            for status in statuses {
                query.append_pair("status", status);
            }
            if attention {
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

    /// `count_executions`: the counts of active executions, of those that
    /// need attention and of those ended since the start of the current UTC
    /// day; the counts name no execution.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no counts.
    pub async fn execution_counts(
        &self,
        token: &AccessToken,
    ) -> Result<ExecutionCounts, CallError> {
        self.read(token, &format!("{OPERATOR}/execution_count"))
            .await
    }

    /// `get_execution`: the execution `uid` with its records.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no execution.
    pub async fn execution(
        &self,
        token: &AccessToken,
        uid: &str,
    ) -> Result<WorkPlanExecution, CallError> {
        let route = format!(
            "{OPERATOR}/work_plan_execution/{}",
            crate::paths::segment(uid)
        );
        self.read(token, &route).await
    }

    /// `read_history`: the events of the execution `uid` in sequence order,
    /// `fetch` of them from `offset`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no history.
    pub async fn history(
        &self,
        token: &AccessToken,
        uid: &str,
        offset: u32,
        fetch: u32,
    ) -> Result<HistoryPage, CallError> {
        let route = format!(
            "{OPERATOR}/work_plan_execution/{}/history?{}",
            crate::paths::segment(uid),
            window(offset, fetch)
        );
        self.read(token, &route).await
    }

    /// `list_deployments`: the deployments in the order `sort` names, each at
    /// its latest version, `fetch` of them from `offset`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no page.
    pub async fn deployments(
        &self,
        token: &AccessToken,
        sort: Sort<DeploymentKey>,
        offset: u32,
        fetch: u32,
    ) -> Result<DeploymentPage, CallError> {
        let route = format!(
            "{OPERATOR}/deployment?{}&{}",
            sorted(sort),
            window(offset, fetch)
        );
        self.read(token, &route).await
    }

    /// `read_queues`: the depth of every work queue and the scheduler's
    /// state.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no report.
    pub async fn queues(&self, token: &AccessToken) -> Result<QueueReport, CallError> {
        self.read(token, &format!("{OPERATOR}/queue")).await
    }

    /// `list_commit_points`: the commit points in `commit pending` or `held`,
    /// `fetch` of them from `offset`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no page.
    pub async fn commit_points(
        &self,
        token: &AccessToken,
        offset: u32,
        fetch: u32,
    ) -> Result<CommitPointPage, CallError> {
        let route = format!("{OPERATOR}/commit_point?{}", window(offset, fetch));
        self.read(token, &route).await
    }

    /// `read_rates`: the cards each decision module issued and the feedback
    /// they drew, in the order `sort` names.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no rates.
    pub async fn rates(
        &self,
        token: &AccessToken,
        sort: Sort<RateKey>,
    ) -> Result<RatePage, CallError> {
        let route = format!("{OPERATOR}/acceptance_rate?{}", sorted(sort));
        self.read(token, &route).await
    }

    /// `list_operator_actions`: the operator actions in the order `sort`
    /// names, `fetch` of them from `offset`.
    ///
    /// # Errors
    ///
    /// Returns the [`CallError`] of a call that brought back no page.
    pub async fn actions(
        &self,
        token: &AccessToken,
        sort: Sort<ActionKey>,
        offset: u32,
        fetch: u32,
    ) -> Result<ActionPage, CallError> {
        let route = format!(
            "{OPERATOR}/operator_action?{}&{}",
            sorted(sort),
            window(offset, fetch)
        );
        self.read(token, &route).await
    }
}
