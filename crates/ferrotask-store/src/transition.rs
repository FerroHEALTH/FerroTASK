// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A task transition or allocation in one transaction (`docs/architecture.md`
//! section 8.2).
//!
//! [`apply`] reads the task row, hands it to the caller's decision (the
//! verb against the transition table and the automation policy, or an
//! allocation operation, which the engine owns), writes the new state and
//! owner with the row version compared, and appends the history records,
//! all in one transaction. A concurrent change of the same task loses the
//! version comparison and is refused with [`TransitionError::Conflict`], so
//! a change is applied once and two replicas never both claim one task. No
//! specification governs this: our own design.

use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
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
#[derive(Debug, Clone, PartialEq)]
pub struct TaskRow {
    /// The lifecycle state.
    pub lifecycle_state: String,
    /// The party that claimed or was assigned the task.
    pub owner: Option<PartyProxy>,
    /// The row version.
    pub row_version: i64,
}

/// What the caller's decision writes: the new state and owner and their
/// history records, appended in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// The lifecycle state the change reaches.
    pub lifecycle_state: String,
    /// The task's owner after the change.
    pub owner: Option<PartyProxy>,
    /// The history records of the change, at least one.
    pub records: Vec<Record>,
}

/// A transition that committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    /// The task row's new version.
    pub row_version: i64,
    /// The history head the last record made.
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
    /// The decision returned no history record.
    #[error("the transition has no history record")]
    Unrecorded,
    /// The stored owner is no `PARTY_PROXY`, or the new one cannot be
    /// encoded.
    #[error("the task's owner is not a PARTY_PROXY")]
    Owner(#[source] serde_json::Error),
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
/// with the decision's error, [`TransitionError::Unrecorded`] for a step
/// with no record, [`TransitionError::Owner`] for an owner that is no
/// `PARTY_PROXY`, and [`TransitionError::History`] or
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
    let row: Option<(String, Option<String>, i64)> = sqlx::query_as(
        "SELECT lifecycle_state, owner::text, row_version FROM task_state \
         WHERE instance_id = $1 AND task_path = $2",
    )
    .bind(task.instance_id)
    .bind(task.task_path)
    .fetch_optional(&mut *tx)
    .await
    .map_err(TransitionError::Store)?;
    let Some((lifecycle_state, owner, row_version)) = row else {
        return Err(TransitionError::NotFound);
    };
    if row_version != expected {
        return Err(TransitionError::Conflict { expected });
    }
    let owner = owner
        .map(|owner| serde_json::from_str(&owner))
        .transpose()
        .map_err(TransitionError::Owner)?;
    let step = decide(&TaskRow {
        lifecycle_state,
        owner,
        row_version,
    })
    .map_err(TransitionError::Refused)?;
    let owner = step
        .owner
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(TransitionError::Owner)?;
    let next = expected
        .checked_add(1)
        .ok_or(TransitionError::Conflict { expected })?;
    let updated = sqlx::query(
        "UPDATE task_state SET lifecycle_state = $1, owner = $6::jsonb, row_version = $2 \
         WHERE instance_id = $3 AND task_path = $4 AND row_version = $5",
    )
    .bind(&step.lifecycle_state)
    .bind(next)
    .bind(task.instance_id)
    .bind(task.task_path)
    .bind(expected)
    .bind(owner)
    .execute(&mut *tx)
    .await
    .map_err(TransitionError::Store)?;
    if updated.rows_affected() != 1 {
        return Err(TransitionError::Conflict { expected });
    }
    let mut head = None;
    for record in &step.records {
        head = Some(
            history::append(&mut tx, task.instance_id, record)
                .await
                .map_err(TransitionError::History)?,
        );
    }
    let head = head.ok_or(TransitionError::Unrecorded)?;
    tx.commit().await.map_err(TransitionError::Store)?;
    Ok(Applied {
        row_version: next,
        head,
    })
}
