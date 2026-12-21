// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reads of the operations pages over the operator API: the executions,
//! their counts, the queues and the acceptance rates.

use ferrotask_operator_api::execution::{ExecutionCounts, ExecutionPage};
use ferrotask_operator_api::governance::{QueueReport, RatePage};
use ferrotask_operator_api::paths::OPERATOR;
use ferrotask_operator_api::sort::{ExecutionKey, RateKey, Sort};

use super::{AccessToken, CallError, Ferrotask, MAX_FETCH};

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
    /// order, `fetch` at most.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn executions(
        &self,
        token: &AccessToken,
        filter: ExecutionFilter<'_>,
        sort: Sort<ExecutionKey>,
        fetch: u32,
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
            query.finish()
        };
        let route = format!("{OPERATOR}/work_plan_execution?{query}");
        self.read(token, &route).await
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

    /// The cards each decision module issued and the feedback they drew.
    ///
    /// # Errors
    /// Returns the [`CallError`] of the call.
    pub async fn rates(
        &self,
        token: &AccessToken,
        sort: Sort<RateKey>,
    ) -> Result<RatePage, CallError> {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(sort.pairs())
            .finish();
        self.read(token, &format!("{OPERATOR}/acceptance_rate?{query}"))
            .await
    }
}
