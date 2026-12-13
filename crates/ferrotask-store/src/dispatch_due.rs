// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The marks of the task executions due to be decided by the dispatch lane
//! (`docs/architecture.md` section 7.6).
//!
//! The store's own trigger marks each task execution that becomes
//! `available`, in the transaction that moves it. The lane takes the marks
//! ([`take`]), drops each it dispatched or that is no system request
//! ([`done`]), and holds one whose dispatch was refused with its refusal
//! ([`hold`]) until the runtime settings move past the version it was
//! refused under. No specification governs this: our own design.

use sqlx::PgConnection;
use uuid::Uuid;

use crate::halt::{self, HaltError};

/// One mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    /// The task execution.
    pub task: Uuid,
    /// Its work plan execution.
    pub execution_id: Uuid,
    /// The execution's subject key, when its records are sealed.
    pub key_id: Option<Uuid>,
}

/// A mark step that failed; its transaction commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DueError {
    /// The halts in force could not be read.
    #[error(transparent)]
    Halts(#[from] HaltError),
    /// A statement failed.
    #[error("a dispatch mark statement failed")]
    Store(#[from] sqlx::Error),
}

/// Takes up to `limit` marks, oldest first, locked for the rest of `tx`.
///
/// No other replica takes a locked mark. It takes every mark not held, and
/// every held mark once the settings are past the version `settings` it was
/// held under.
///
/// A mark is left while the global halt or a halt of its execution's
/// artefact is set, and while its execution is suspended, as a due hold is
/// (`moves::due_holds`).
///
/// # Errors
///
/// Returns [`DueError::Halts`] when the halts cannot be read and
/// [`DueError::Store`] when the read fails.
pub async fn take(tx: &mut PgConnection, settings: i64, limit: i64) -> Result<Vec<Due>, DueError> {
    let halts = halt::in_force(&mut *tx).await?;
    if halts.all() {
        return Ok(Vec::new());
    }
    let halted: Vec<Vec<u8>> = halts.artefacts.iter().map(|hash| hash.to_vec()).collect();
    let rows: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT d.item_execution_id, i.execution_id, p.key_id FROM dispatch_due d \
         JOIN item_execution i ON i.item_execution_id = d.item_execution_id \
         JOIN work_plan_execution p ON p.execution_id = i.execution_id \
         WHERE (d.held_version IS NULL OR d.held_version < $1) \
           AND p.status <> 'suspended' AND NOT p.artefact_hash = ANY($2) \
         ORDER BY d.marked_at, d.item_execution_id LIMIT $3 FOR UPDATE OF d SKIP LOCKED",
    )
    .bind(settings)
    .bind(halted)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(task, execution_id, key_id)| Due {
            task,
            execution_id,
            key_id,
        })
        .collect())
}

/// Drops the mark of `task`, inside `tx`.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn done(tx: &mut PgConnection, task: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM dispatch_due WHERE item_execution_id = $1")
        .bind(task)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// Holds the mark of `task` with `refusal`, refused under the settings
/// version `settings`, inside `tx`, marking the task when no mark stands.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn hold(
    tx: &mut PgConnection,
    task: Uuid,
    settings: i64,
    refusal: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO dispatch_due (item_execution_id, held_version, refusal) VALUES ($1, $2, $3) \
         ON CONFLICT (item_execution_id) DO UPDATE SET held_version = $2, refusal = $3",
    )
    .bind(task)
    .bind(settings)
    .bind(refusal)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Returns the refusal the mark of `task` is held with, if it is held.
///
/// # Errors
///
/// Returns the failing statement's error.
pub async fn refusal(conn: &mut PgConnection, task: Uuid) -> Result<Option<String>, sqlx::Error> {
    let refusal: Option<Option<String>> =
        sqlx::query_scalar("SELECT refusal FROM dispatch_due WHERE item_execution_id = $1")
            .bind(task)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(refusal.flatten())
}
