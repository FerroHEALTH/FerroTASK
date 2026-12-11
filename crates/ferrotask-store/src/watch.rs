// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The watch index of the PROC 2.0.0 draft, "Data requirements and change
//! detection" (`docs/architecture.md` section 9.3).
//!
//! A watch names the EHR a variable is read against, by the random id of
//! its `subject_key` row, and the archetype id, and optionally the
//! template id, of one requirement of the variable. It is armed in the live
//! scope of the item that needs it and disarmed when that scope is left
//! (`scope::leave`), so the watches in force stay bounded by the open items.
//! [`matching`] finds the live watches a change concerns with one lookup
//! across every execution, by the EHR's index under every retained lookup
//! key and the archetype ids of the changed composition's template, and
//! [`note`] records that a watched variable is to be read again, once per
//! watch and contribution, since the feed delivers at least once. No
//! specification governs the storage: our own design.

use sqlx::PgConnection;
use uuid::Uuid;

use crate::scope::{ScopeId, WatchId, is_left_scope_refusal};

/// A watch to arm.
#[derive(Debug, Clone)]
pub struct NewWatch<'a> {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The live scope of the item that needs the variable (section 7.5).
    pub scope: ScopeId,
    /// The `subject_key` id of the EHR the variable is read against.
    pub key_id: Uuid,
    /// The requirement's archetype id.
    pub archetype_id: &'a str,
    /// The requirement's template id, when it names one.
    pub template_id: Option<&'a str>,
    /// The variable read again on a matching change.
    pub variable: &'a str,
}

/// A live watch a change matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watched {
    /// The watch.
    pub id: WatchId,
    /// Its work plan execution.
    pub execution_id: Uuid,
    /// The scope it is armed in.
    pub scope: ScopeId,
    /// The variable read again.
    pub variable: String,
}

/// A watched variable to read again, recorded by [`note`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reread {
    /// The watch that matched.
    pub watch: WatchId,
    /// The variable read again.
    pub variable: String,
    /// The contribution that changed the record.
    pub contribution: String,
}

/// A watch operation that was not applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WatchError {
    /// The scope is left, or a transaction leaving it committed first.
    #[error("the scope is left")]
    ScopeLeft,
    /// A statement failed.
    #[error("a watch statement failed")]
    Store(#[source] sqlx::Error),
}

/// Arms `watch` in `tx`, and returns its id.
///
/// # Errors
///
/// Returns [`WatchError::ScopeLeft`] when the scope is left, and
/// [`WatchError::Store`] when a statement fails, the scope belongs to
/// another execution or the key names no subject.
pub async fn arm(tx: &mut PgConnection, watch: &NewWatch<'_>) -> Result<WatchId, WatchError> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO watch (watch_id, execution_id, scope_id, key_id, archetype_id, template_id, variable) \
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6) RETURNING watch_id",
    )
    .bind(watch.execution_id)
    .bind(watch.scope.0)
    .bind(watch.key_id)
    .bind(watch.archetype_id)
    .bind(watch.template_id)
    .bind(watch.variable)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        if is_left_scope_refusal(&error, "watch_in_live_scope") {
            WatchError::ScopeLeft
        } else {
            WatchError::Store(error)
        }
    })?;
    Ok(WatchId(id))
}

/// Returns the live watches of the EHR whose index under some retained
/// lookup key is one of `ehr_indexes` that name one of `archetype_ids`,
/// and no template or `template_id`, in watch id order.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the read fails.
pub async fn matching(
    tx: &mut PgConnection,
    ehr_indexes: &[Vec<u8>],
    archetype_ids: &[String],
    template_id: Option<&str>,
) -> Result<Vec<Watched>, WatchError> {
    if archetype_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(Uuid, Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT w.watch_id, w.execution_id, w.scope_id, w.variable FROM watch w \
         JOIN subject_key k ON k.key_id = w.key_id \
         WHERE k.ehr_index = ANY($1) AND w.archetype_id = ANY($2) AND w.disarmed_at IS NULL \
           AND (w.template_id IS NULL OR w.template_id = $3) \
         ORDER BY w.watch_id",
    )
    .bind(ehr_indexes)
    .bind(archetype_ids)
    .bind(template_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(WatchError::Store)?;
    Ok(rows
        .into_iter()
        .map(|(id, execution_id, scope, variable)| Watched {
            id: WatchId(id),
            execution_id,
            scope: ScopeId(scope),
            variable,
        })
        .collect())
}

/// Records in `tx` that `watched` is to be read again for the commit of
/// `contribution` at `committed_at` (RFC 3339), and returns whether it was
/// new: the same watch and contribution are recorded once.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the write fails or `committed_at` is
/// no instant.
pub async fn note(
    tx: &mut PgConnection,
    watched: &Watched,
    contribution: &str,
    committed_at: Option<&str>,
) -> Result<bool, WatchError> {
    let written = sqlx::query(
        "INSERT INTO watch_reread (watch_id, execution_id, contribution, committed_at) \
         VALUES ($1, $2, $3, $4::timestamptz) ON CONFLICT (watch_id, contribution) DO NOTHING",
    )
    .bind(watched.id.0)
    .bind(watched.execution_id)
    .bind(contribution)
    .bind(committed_at)
    .execute(&mut *tx)
    .await
    .map_err(WatchError::Store)?;
    Ok(written.rows_affected() == 1)
}

/// Returns the variables of `execution_id` to read again, in the order
/// they were recorded.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the read fails.
pub async fn rereads(
    connection: &mut PgConnection,
    execution_id: Uuid,
) -> Result<Vec<Reread>, WatchError> {
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT r.watch_id, w.variable, r.contribution FROM watch_reread r \
         JOIN watch w ON w.watch_id = r.watch_id \
         WHERE r.execution_id = $1 ORDER BY r.noted_at, r.watch_id, r.contribution",
    )
    .bind(execution_id)
    .fetch_all(&mut *connection)
    .await
    .map_err(WatchError::Store)?;
    Ok(rows
        .into_iter()
        .map(|(watch, variable, contribution)| Reread {
            watch: WatchId(watch),
            variable,
            contribution,
        })
        .collect())
}

/// Returns how many watches are live, across every execution.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the read fails.
pub async fn live(connection: &mut PgConnection) -> Result<i64, WatchError> {
    sqlx::query_scalar("SELECT count(*) FROM watch WHERE disarmed_at IS NULL")
        .fetch_one(&mut *connection)
        .await
        .map_err(WatchError::Store)
}
