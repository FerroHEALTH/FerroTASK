// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The commit lane's lease on a point (`docs/architecture.md` section 9.4).
//!
//! A short transaction claims points for a claimant until an instant and
//! commits, and the transaction that records an outcome holds the lease.
//! No specification governs this: our own design.

use super::claim::claimed;
use jiff::{RoundMode, SignedDuration, TimestampRound, Unit};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{ClaimRow, Claimed, CommitPointError};
use crate::clock;
use crate::halt::Halts;

/// A lease on a claimed point: who holds it and until when, in
/// microseconds of the database clock since the epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease<'a> {
    /// The claimant that holds it.
    pub claimant: &'a str,
    /// When it ends.
    pub until: i64,
}

/// Claims up to `limit` points in `intent` or `commit pending` for
/// `claimant`, for `lease`, inside `tx`, and returns them with the instant
/// their lease ends; the caller commits `tx` before it calls the CDR.
///
/// A point is claimed when its next attempt is due or `halts` halts the
/// artefact that generated it, so a halt reaches it at once, and no lease
/// on it holds, the one due earliest first, skipping the points another
/// transaction holds and those in `attempted`, the points the caller has
/// already attempted in this pass.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the statement fails,
/// [`CommitPointError::Delay`] for a lease no interval holds and
/// [`CommitPointError::UnknownState`] for a state this build does not know.
pub async fn claim(
    tx: &mut PgConnection,
    (claimant, lease): (&str, std::time::Duration),
    limit: usize,
    attempted: &[Uuid],
    halts: &Halts,
) -> Result<(Vec<Claimed>, i64), CommitPointError> {
    let halted: Vec<Vec<u8>> = halts.artefacts.iter().map(|hash| hash.to_vec()).collect();
    let micros = i64::try_from(lease.as_micros()).map_err(|_overflow| CommitPointError::Delay)?;
    let until = clock::now(&mut *tx)
        .await?
        .checked_add(SignedDuration::from_micros(micros))
        .and_then(|until| {
            until.round(
                TimestampRound::new()
                    .smallest(Unit::Millisecond)
                    .mode(RoundMode::Trunc),
            )
        })
        .map_err(|_range| CommitPointError::Delay)?
        .as_microsecond();
    let rows: Vec<ClaimRow> = sqlx::query_as(concat!(
        "UPDATE commit_point SET claimed_by = $1, \
           claimed_until = timestamptz 'epoch' + $2 * interval '1 microsecond' \
         WHERE commit_id IN ( \
           SELECT commit_id FROM commit_point WHERE commit_state IN ('intent', 'commit pending') \
           AND (next_attempt_at <= clock_timestamp() OR $3 OR artefact_hash = ANY($4)) \
           AND (claimed_until IS NULL OR claimed_until <= clock_timestamp()) \
           AND commit_id <> ALL($6) \
           ORDER BY next_attempt_at, commit_id LIMIT $5 FOR UPDATE SKIP LOCKED) \
         RETURNING commit_id, execution_id, decision_uid, artefact_hash, commit_key, template_id, \
         commit_state, attempts, description, key_id, seal_algorithm, ehr_id_sealed, \
         composition_sealed, act_sealed, ",
        category_column!("7")
    ))
    .bind(claimant)
    .bind(until)
    .bind(halts.all())
    .bind(halted)
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .bind(attempted)
    .bind(crate::history::DECISION_RECORD)
    .fetch_all(&mut *tx)
    .await?;
    let mut claimed = rows
        .into_iter()
        .map(claimed)
        .collect::<Result<Vec<_>, _>>()?;
    claimed.sort_by_key(|point| point.commit_id);
    Ok((claimed, until))
}

/// Locks the point `commit_id` inside `tx` while `lease` holds it, and
/// returns whether it does; a point whose lease ended and was claimed
/// again, or whose state moved, is not the caller's to record.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the statement fails.
pub async fn leased(
    tx: &mut PgConnection,
    commit_id: Uuid,
    lease: Lease<'_>,
) -> Result<bool, CommitPointError> {
    let held: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM commit_point WHERE commit_id = $1 AND claimed_by = $2 \
         AND claimed_until = timestamptz 'epoch' + $3 * interval '1 microsecond' \
         AND commit_state IN ('intent', 'commit pending') FOR UPDATE",
    )
    .bind(commit_id)
    .bind(lease.claimant)
    .bind(lease.until)
    .fetch_optional(&mut *tx)
    .await?;
    Ok(held.is_some())
}

/// Returns whether the CDR's silence on the key of the point `commit_id`
/// proves nothing: its execution is older than a restore, and no operator
/// has released the point.
///
/// Such an execution can derive a key again that it committed under in the
/// lost window (`docs/architecture.md` section 9.4). A decision record's
/// key names a record made anew, so it is never one of those.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the statement fails.
pub async fn restored(tx: &mut PgConnection, commit_id: Uuid) -> Result<bool, CommitPointError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM commit_point p \
           JOIN work_plan_execution e ON e.execution_id = p.execution_id \
           JOIN restore_epoch r ON r.record_kind = 'epoch' AND e.created_at <= r.restored_at \
         WHERE p.commit_id = $1 AND p.decided_by IS NULL)",
    )
    .bind(commit_id)
    .fetch_one(&mut *tx)
    .await?)
}
