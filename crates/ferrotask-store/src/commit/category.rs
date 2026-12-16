// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The data category a commit point's history is retained as.

use sqlx::PgConnection;
use uuid::Uuid;

use super::CommitPointError;
use crate::history;

/// The data category the history of the point `commit_id` is retained
/// as: its execution's, which the execution took from its deployment, or
/// the category of the decision record that owns it.
///
/// # Errors
///
/// Returns [`CommitPointError::Unknown`] for no such point,
/// [`CommitPointError::NoDecision`] for a decision record that is not
/// held, and [`CommitPointError::Store`] when the statement fails.
pub(super) async fn category(
    tx: &mut PgConnection,
    commit_id: Uuid,
) -> Result<String, CommitPointError> {
    // NOTE: FerroHEALTH governance profile, "Deployments": an execution's records are retained as the data category of the deployment it was created through.
    let found: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT (SELECT e.data_category FROM work_plan_execution e \
         WHERE e.execution_id = p.execution_id), \
         (SELECT h.data_category FROM history h \
         WHERE h.instance_id = p.decision_uid AND h.event_kind = $2) \
         FROM commit_point p WHERE p.commit_id = $1",
    )
    .bind(commit_id)
    .bind(history::DECISION_RECORD)
    .fetch_optional(&mut *tx)
    .await?;
    match found.ok_or(CommitPointError::Unknown)? {
        (Some(execution), _) => Ok(execution),
        (None, Some(decision)) => Ok(decision),
        (None, None) => Err(CommitPointError::NoDecision),
    }
}
