// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A task transition in one transaction (`docs/architecture.md` section
//! 8.2).
//!
//! [`apply`] reads the task row, hands it to the caller's decision (the
//! verb against the transition table and the automation policy, which the
//! engine owns), writes the new state with the row version compared, and
//! appends the history record, all in one transaction. A concurrent
//! transition on the same task loses the version comparison and is refused
//! with [`TransitionError::Conflict`], so a transition is applied once. No
//! specification governs this: our own design.

use sqlx::PgPool;
use uuid::Uuid;

use crate::history::{self, Head, HistoryError, Record};

/// A task of one instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskKey<'a> {
    /// The plan instance.
    pub instance_id: Uuid,
    /// The task's path in the plan.
    pub task_path: &'a str,
}

/// A task row as the transition reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRow {
    /// The lifecycle state.
    pub lifecycle_state: String,
    /// The row version.
    pub row_version: i64,
}

/// What the caller's decision writes: the new state and its history record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The lifecycle state the transition reaches.
    pub lifecycle_state: String,
    /// The history record of the transition.
    pub record: Record,
}

/// A transition that committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    /// The task row's new version.
    pub row_version: i64,
    /// The history head the record made.
    pub head: Head,
}

/// A transition that was not applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TransitionError<E: std::error::Error + 'static> {
    /// The task does not exist.
    #[error("the task does not exist")]
    NotFound,
    /// The task's row version is not the one the transition expected: a
    /// concurrent transition committed first.
    #[error("the task changed under the transition")]
    Conflict {
        /// The row version the transition expected.
        expected: i64,
    },
    /// The caller's decision refused the transition.
    #[error("the transition was refused")]
    Refused(#[source] E),
    /// The history append failed.
    #[error("the transition's history record was not written")]
    History(#[source] HistoryError),
    /// A statement failed.
    #[error("a transition statement failed")]
    Store(#[source] sqlx::Error),
}

/// Applies a transition of `task` that expects the row version `expected`,
/// with the step `decide` returns for the row it reads.
///
/// # Errors
///
/// Returns [`TransitionError::NotFound`] for no such task,
/// [`TransitionError::Conflict`] when the row version is not `expected` or
/// a concurrent transition commits first, [`TransitionError::Refused`]
/// with the decision's error, and [`TransitionError::History`] or
/// [`TransitionError::Store`] when a write fails. Nothing is stored unless
/// the transition commits.
pub async fn apply<E, F>(
    pool: &PgPool,
    task: TaskKey<'_>,
    expected: i64,
    decide: F,
) -> Result<Applied, TransitionError<E>>
where
    E: std::error::Error + 'static,
    F: FnOnce(&TaskRow) -> Result<Step, E>,
{
    let mut tx = pool.begin().await.map_err(TransitionError::Store)?;
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT lifecycle_state, row_version FROM task_state \
         WHERE instance_id = $1 AND task_path = $2",
    )
    .bind(task.instance_id)
    .bind(task.task_path)
    .fetch_optional(&mut *tx)
    .await
    .map_err(TransitionError::Store)?;
    let Some((lifecycle_state, row_version)) = row else {
        return Err(TransitionError::NotFound);
    };
    if row_version != expected {
        return Err(TransitionError::Conflict { expected });
    }
    let step = decide(&TaskRow {
        lifecycle_state,
        row_version,
    })
    .map_err(TransitionError::Refused)?;
    let next = expected
        .checked_add(1)
        .ok_or(TransitionError::Conflict { expected })?;
    let updated = sqlx::query(
        "UPDATE task_state SET lifecycle_state = $1, row_version = $2 \
         WHERE instance_id = $3 AND task_path = $4 AND row_version = $5",
    )
    .bind(&step.lifecycle_state)
    .bind(next)
    .bind(task.instance_id)
    .bind(task.task_path)
    .bind(expected)
    .execute(&mut *tx)
    .await
    .map_err(TransitionError::Store)?;
    if updated.rows_affected() != 1 {
        return Err(TransitionError::Conflict { expected });
    }
    let head = history::append(&mut tx, task.instance_id, &step.record)
        .await
        .map_err(TransitionError::History)?;
    tx.commit().await.map_err(TransitionError::Store)?;
    Ok(Applied {
        row_version: next,
        head,
    })
}
