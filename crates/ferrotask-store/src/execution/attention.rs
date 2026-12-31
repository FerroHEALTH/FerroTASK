// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What each listed work plan execution needs attention for
//! (`docs/architecture.md` section 12).
//!
//! The conditions are those of [`super::listing::NEEDS_ATTENTION`], read
//! from the columns the store keeps in the clear, so no record is opened:
//! of each execution the first condition in the order of
//! [`AttentionCondition::ALL`], the oldest within it. No specification governs
//! this: our own design.

use std::collections::BTreeMap;

use ferrotask_operator_api::execution::AttentionCondition;
use sqlx::PgConnection;
use uuid::Uuid;

use super::ExecutionError;
use super::listing::instant;

/// What one execution needs attention for, as the store reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Noted {
    /// The condition.
    pub condition: AttentionCondition,
    /// Since when it holds, RFC 3339 in UTC, where the store records it.
    pub since: Option<String>,
    /// The code a refused callback was answered with, for that condition.
    pub refusal: Option<String>,
    /// The plan item of the task it is about, where it is about one.
    pub item_id: Option<String>,
    /// When that task is due, RFC 3339 in UTC.
    pub due_time: Option<String>,
}

/// The rows of every condition, ranked in the order of
/// [`AttentionCondition::ALL`], each with the item execution it is about.
const CONDITIONS: &str = "w AS (SELECT execution_id, ended_at FROM work_plan_execution \
       WHERE execution_id = ANY($1)), \
     c AS ( \
       SELECT p.execution_id, CASE p.commit_state WHEN 'held' THEN 0 ELSE 1 END AS rank, \
         p.created_at AS since, NULL::uuid AS item, NULL::text AS refusal \
       FROM commit_point p JOIN w ON w.execution_id = p.execution_id \
       WHERE p.commit_state IN ('held', 'commit pending') \
       UNION ALL \
       SELECT i.execution_id, 2, NULL, i.item_execution_id, NULL \
       FROM item_execution i JOIN w ON w.execution_id = i.execution_id \
       WHERE w.ended_at IS NULL AND i.state = 'failed' AND NOT EXISTS \
         (SELECT 1 FROM item_execution r WHERE r.retry_of = i.item_execution_id) \
       UNION ALL \
       SELECT d.execution_id, 3, d.callback_refused_at, d.task_execution_id, d.callback_refusal \
       FROM dispatch d JOIN w ON w.execution_id = d.execution_id \
       WHERE w.ended_at IS NULL AND d.dispatch_state = 'open' \
         AND d.callback_refused_at IS NOT NULL \
       UNION ALL \
       SELECT t.execution_id, 4, t.due_at, s.record_uid, NULL \
       FROM timer t JOIN w ON w.execution_id = t.execution_id \
       LEFT JOIN scope s ON s.scope_id = t.scope_id AND s.kind = 'task_execution' \
       WHERE w.ended_at IS NULL AND t.fired_at IS NULL AND t.claimed_at IS NULL \
         AND t.disarmed_at IS NULL AND t.due_at <= clock_timestamp() \
       UNION ALL \
       SELECT p.execution_id, 5, NULL, i.item_execution_id, NULL \
       FROM proposal p JOIN w ON w.execution_id = p.execution_id \
       LEFT JOIN item_execution i ON i.execution_id = p.execution_id \
         AND i.item_execution_id::text = p.target \
       WHERE w.ended_at IS NULL AND p.proposal_state = 'pending')";

/// A row of the read: the execution, the rank of its condition, since when,
/// the code of a refused callback, the item id and the due second and
/// nanosecond.
type NotedRow = (
    Uuid,
    i32,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i32>,
);

/// Reads what each of `executions` needs attention for, keyed by execution;
/// an execution that needs none has no entry.
///
/// # Errors
///
/// Returns [`ExecutionError::Inconsistent`] for a stored due instant out of
/// range, and [`ExecutionError::Store`] when the read fails.
pub async fn noted(
    conn: &mut PgConnection,
    executions: &[Uuid],
) -> Result<BTreeMap<Uuid, Noted>, ExecutionError> {
    let statement = format!(
        "WITH {CONDITIONS} \
         SELECT DISTINCT ON (a.execution_id) a.execution_id, a.rank, {since}, a.refusal, i.item_id, \
           i.due_second, i.due_nanosecond \
         FROM c a LEFT JOIN item_execution i ON i.item_execution_id = a.item \
         ORDER BY a.execution_id, a.rank, a.since NULLS LAST",
        since = instant("a.since"),
    );
    let rows: Vec<NotedRow> = sqlx::query_as(sqlx::AssertSqlSafe(statement))
        .bind(executions)
        .fetch_all(&mut *conn)
        .await?;
    rows.into_iter()
        .map(
            |(execution, rank, since, refusal, item_id, second, nanosecond)| {
                let condition = usize::try_from(rank)
                    .ok()
                    .and_then(|rank| AttentionCondition::ALL.get(rank).copied())
                    .ok_or(ExecutionError::Inconsistent)?;
                let due_time = match (second, nanosecond) {
                    (Some(second), Some(nanosecond)) => Some(
                        jiff::Timestamp::new(second, nanosecond)
                            .map_err(|_unread| ExecutionError::Inconsistent)?
                            .to_string(),
                    ),
                    _ => None,
                };
                Ok((
                    execution,
                    Noted {
                        condition,
                        since,
                        refusal,
                        item_id,
                        due_time,
                    },
                ))
            },
        )
        .collect()
}
