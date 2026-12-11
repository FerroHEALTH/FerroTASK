// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The recovery of a restore in safe mode (`docs/architecture.md` section
//! 25.1): the lost executions it records and the restore report the
//! operator reads before the lift.
//!
//! [`since`] names the restore point the lost-execution read starts from,
//! the one the current safe mode's restore epoch signed. [`record_lost`]
//! keeps each execution the CDR names that the restored store does not
//! hold, for `restore-anchor --lost-instances` to sign. [`report`] states
//! the epoch, the replay window and its refusals, the window of changes the
//! restore lost, the erasure replay and the erasure entries whose key is
//! gone, the held commit points, the lost
//! executions and the entries a fork record superseded. It names no EHR id
//! and no clinical value. No specification governs this: our own design.

use jiff::Timestamp;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::journal::{JournalError, SafeMode, safe_mode};

/// A recovery read or write that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RecoveryError {
    /// A statement failed.
    #[error("a recovery statement failed")]
    Store(#[from] sqlx::Error),
    /// The safe mode could not be read.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// A stored instant is out of range.
    #[error("a stored instant is out of range")]
    Instant(#[source] jiff::Error),
}

fn instant(micros: i64) -> Result<Timestamp, RecoveryError> {
    Timestamp::from_microsecond(micros).map_err(RecoveryError::Instant)
}

/// The restore epoch of `mode`: its id, restore point, the end of the lost
/// window and the roots it superseded.
async fn epoch_of(
    connection: &mut PgConnection,
    mode: SafeMode,
) -> Result<Option<Epoch>, RecoveryError> {
    let row: Option<(i64, i64, i64, Vec<Vec<u8>>)> = sqlx::query_as(
        "SELECT e.epoch_id, (extract(epoch FROM e.restore_point) * 1000000)::bigint, \
         (extract(epoch FROM e.restored_at) * 1000000)::bigint, e.superseded_roots \
         FROM restore_epoch e JOIN journal_outbox o \
           ON o.entry_hash = e.journal_entry AND o.superseded_by IS NULL \
         WHERE e.record_kind = 'epoch' AND o.seq >= $1 ORDER BY e.epoch_id DESC LIMIT 1",
    )
    .bind(mode.journal_seq)
    .fetch_optional(&mut *connection)
    .await?;
    row.map(|(epoch_id, restore_point, window_end, superseded)| {
        Ok(Epoch {
            id: epoch_id,
            restore_point: instant(restore_point)?,
            window_end: instant(window_end)?,
            superseded: superseded.iter().map(hex::encode).collect(),
        })
    })
    .transpose()
}

/// Returns the safe mode in effect and the restore point its epoch signed,
/// or `None` outside safe mode or before the epoch is written.
///
/// # Errors
///
/// Returns [`RecoveryError`] when a read fails.
pub async fn since(pool: &PgPool) -> Result<Option<(SafeMode, Timestamp)>, RecoveryError> {
    let mut connection = pool.acquire().await?;
    let Some(mode) = safe_mode(&mut connection).await? else {
        return Ok(None);
    };
    Ok(epoch_of(&mut connection, mode)
        .await?
        .map(|epoch| (mode, epoch.restore_point)))
}

/// Records, for the safe mode `mode`, each of `executions` the store holds
/// no work plan execution for, and returns those newly recorded.
///
/// # Errors
///
/// Returns [`RecoveryError::Store`] when a statement fails.
pub async fn record_lost(
    pool: &PgPool,
    mode: SafeMode,
    executions: &[Uuid],
) -> Result<Vec<Uuid>, RecoveryError> {
    Ok(sqlx::query_scalar(
        "INSERT INTO lost_instance (safe_mode_id, execution_id) \
         SELECT $1, x FROM unnest($2::uuid[]) AS x \
         WHERE NOT EXISTS (SELECT FROM work_plan_execution w WHERE w.execution_id = x) \
         ON CONFLICT DO NOTHING RETURNING execution_id",
    )
    .bind(mode.id)
    .bind(executions)
    .fetch_all(pool)
    .await?)
}

/// The restore epoch a report names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Epoch {
    /// Its id.
    pub id: i64,
    /// The restore point it signed.
    pub restore_point: Timestamp,
    /// The end of the lost window.
    pub window_end: Timestamp,
    /// The roots of the published heads it superseded, hexadecimal.
    pub superseded: Vec<String>,
}

/// A replay window entry the replay refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// Its sequence.
    pub seq: i64,
    /// Why, as `journal_refused` names it.
    pub reason: String,
}

/// An outbox row a fork record superseded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Superseded {
    /// Its sequence.
    pub seq: i64,
    /// The role whose key signed it.
    pub role: String,
    /// The fork record's sequence.
    pub fork_record: i64,
}

/// The restore report of the safe mode in effect (`docs/architecture.md`
/// section 25.1, "Leaving safe mode").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The safe mode in effect.
    pub safe_mode: SafeMode,
    /// When it was entered.
    pub entered_at: Timestamp,
    /// The restore epoch, `None` before `restore-anchor`.
    pub epoch: Option<Epoch>,
    /// Whether the lost-instance record of the epoch is signed.
    pub lost_record_signed: bool,
    /// Whether every entry of the replay window is replayed or refused.
    pub replayed: bool,
    /// The entries the replay refused.
    pub refused: Vec<Refused>,
    /// The newest entry the sink held when safe mode was entered: changes
    /// the lost store committed after it and before it was lost are gone.
    pub last_published_seq: i64,
    /// Whether the privacy role's `erasure replay` is complete.
    pub erasure_replay_complete: bool,
    /// The window's erasure entries whose subject key the restored store
    /// does not hold, by sequence and key id: the privacy role makes each
    /// request again by EHR id.
    pub erasure_missing: Vec<(i64, Uuid)>,
    /// The feed's `erase` events still waiting to be journalled.
    pub erase_events_pending: i64,
    /// The engine commit points held, by id.
    pub held_commit_points: Vec<Uuid>,
    /// The artefact uploads the replay refused because the CDR now serves
    /// one of their templates with another hash, by content hash: a
    /// deployment that names one serves nothing (section 25.1, step 2).
    pub changed_opt_artefacts: Vec<[u8; 32]>,
    /// The executions the recovery found lost.
    pub lost_executions: Vec<Uuid>,
    /// The outbox rows a fork record superseded.
    pub superseded: Vec<Superseded>,
}

/// Returns the artefact uploads the replay of the safe mode `safe_mode_id`
/// refused for a changed OPT, in sequence order.
async fn changed_opt(
    connection: &mut PgConnection,
    safe_mode_id: i64,
) -> Result<Vec<[u8; 32]>, RecoveryError> {
    let hashes: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT artefact_hash FROM journal_refused \
         WHERE safe_mode_id = $1 AND reason = 'changed_opt' ORDER BY seq",
    )
    .bind(safe_mode_id)
    .fetch_all(&mut *connection)
    .await?;
    Ok(hashes
        .into_iter()
        .map(|hash| {
            <[u8; 32]>::try_from(hash)
                .map_err(|_not_32| sqlx::Error::Decode("an artefact hash is 32 bytes".into()))
        })
        .collect::<Result<Vec<_>, _>>()?)
}

/// Returns the restore report of the safe mode in effect, or `None`
/// outside safe mode.
///
/// # Errors
///
/// Returns [`RecoveryError`] when a read fails.
pub async fn report(pool: &PgPool) -> Result<Option<Report>, RecoveryError> {
    let mut connection = pool.acquire().await?;
    let Some(mode) = safe_mode(&mut connection).await? else {
        return Ok(None);
    };
    let epoch = epoch_of(&mut connection, mode).await?;
    let entered_at: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM recorded_at) * 1000000)::bigint FROM safe_mode \
         WHERE safe_mode_id = $1",
    )
    .bind(mode.id)
    .fetch_one(&mut *connection)
    .await?;
    let lost_record_signed = match &epoch {
        Some(epoch) => {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM restore_epoch \
             WHERE record_kind = 'lost_instances' AND epoch_id > $1)",
            )
            .bind(epoch.id)
            .fetch_one(&mut *connection)
            .await?
        }
        None => false,
    };
    let replayed = crate::journal::replayed(&mut connection, mode).await?;
    let refused = sqlx::query_as::<_, (i64, String)>(
        "SELECT seq, reason FROM journal_refused WHERE safe_mode_id = $1 ORDER BY seq",
    )
    .bind(mode.id)
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .map(|(seq, reason)| Refused { seq, reason })
    .collect();
    let erasure_replay_complete: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM journal_outbox WHERE superseded_by IS NULL AND seq > $1 \
         AND signing_role = 'privacy' \
         AND convert_from(entry, 'UTF8')::jsonb -> 'entry' ->> 'type' = 'erasure_replay_complete')",
    )
    .bind(mode.journal_seq)
    .fetch_one(&mut *connection)
    .await?;
    let erasure_missing: Vec<(i64, Uuid)> = sqlx::query_as(
        "SELECT seq, key_id FROM erasure_replay_missing WHERE safe_mode_id = $1 ORDER BY seq",
    )
    .bind(mode.id)
    .fetch_all(&mut *connection)
    .await?;
    let erase_events_pending: i64 = sqlx::query_scalar("SELECT count(*) FROM erase_event_pending")
        .fetch_one(&mut *connection)
        .await?;
    let held_commit_points: Vec<Uuid> = sqlx::query_scalar(
        "SELECT commit_id FROM commit_point WHERE commit_state = 'held' ORDER BY commit_id",
    )
    .fetch_all(&mut *connection)
    .await?;
    let changed_opt_artefacts = changed_opt(&mut connection, mode.id).await?;
    let lost_executions: Vec<Uuid> = sqlx::query_scalar(
        "SELECT execution_id FROM lost_instance WHERE safe_mode_id = $1 ORDER BY execution_id",
    )
    .bind(mode.id)
    .fetch_all(&mut *connection)
    .await?;
    let superseded = sqlx::query_as::<_, (i64, String, i64)>(
        "SELECT seq, signing_role, superseded_by FROM journal_outbox \
         WHERE superseded_by IS NOT NULL ORDER BY superseded_by, seq",
    )
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .map(|(seq, role, fork_record)| Superseded {
        seq,
        role,
        fork_record,
    })
    .collect();
    Ok(Some(Report {
        safe_mode: mode,
        entered_at: instant(entered_at)?,
        epoch,
        lost_record_signed,
        replayed,
        refused,
        last_published_seq: mode.window_sink_seq,
        erasure_replay_complete,
        erasure_missing,
        erase_events_pending,
        held_commit_points,
        changed_opt_artefacts,
        lost_executions,
        superseded,
    }))
}
