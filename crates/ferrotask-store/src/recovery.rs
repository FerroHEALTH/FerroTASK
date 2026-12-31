// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The recovery of a restore in safe mode (`docs/architecture.md` section
//! 25.1): the lost executions it records and the restore report the
//! operator reads before the lift.
//!
//! [`since`] names the restore point the lost-execution read starts from,
//! the one the current safe mode's restore epoch signed. [`record_lost`]
//! keeps each execution the CDR names that the restored store does not
//! hold, for `restore-anchor --lost-instances` to sign. [`rearm()`]
//! recomputes the timers of every execution not ended from its state, once
//! per safe mode, and records that it ran. [`report`] states
//! the epoch, the replay window and its refusals, the window of changes the
//! restore lost, the erasure replay and the erasure entries whose key is
//! gone, the held commit points, the lost
//! executions and the entries a fork record superseded. It names no EHR id
//! and no clinical value. No specification governs this: our own design.

use jiff::Timestamp;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::journal::JournalError;

use crate::journal::safe_mode::{SafeMode, safe_mode};
use crate::keys::Keys;
use crate::rearm::{self, Held, RearmError};
use crate::seal::Kek;
use crate::subject::Keyring;
use crate::subject::{self, SubjectError};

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
    /// The subject key of an execution could not be opened.
    #[error(transparent)]
    Subject(#[from] SubjectError),
    /// The timers of an execution could not be recomputed.
    #[error(transparent)]
    Rearm(#[from] RearmError),
    /// A count is out of range.
    #[error("a count is out of range")]
    Count(#[source] std::num::TryFromIntError),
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
            restore_point: Timestamp::from_microsecond(restore_point)
                .map_err(RecoveryError::Instant)?,
            window_end: Timestamp::from_microsecond(window_end).map_err(RecoveryError::Instant)?,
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

/// What the recomputation of the timers of a safe mode did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rearmed {
    /// The executions not ended whose timers it recomputed.
    pub executions: i64,
    /// The timers it armed.
    pub timers: i64,
}

/// Recomputes the timers of every work plan execution not ended from its
/// state, once per safe mode, and records and returns what it did.
///
/// Each execution runs in its own transaction, its records opened with the
/// subject keys `kek` unwraps (`docs/architecture.md` section 25.1, step
/// 5). `None` outside safe mode, before the epoch, or once it ran for this
/// safe mode. An execution whose subject key an erasure deleted holds no
/// record to derive from, so every unfired timer of it is disarmed. The
/// claim holds every timer until the lift.
///
/// # Errors
///
/// Returns [`RecoveryError`] when a read or write fails, a subject key does
/// not open, or the timers of an execution cannot be recomputed; nothing
/// is recorded, so the next call runs again.
pub async fn rearm(
    pool: &PgPool,
    kek: &std::sync::Arc<Kek>,
) -> Result<Option<Rearmed>, RecoveryError> {
    let mut connection = pool.acquire().await?;
    let Some(mode) = safe_mode(&mut connection).await? else {
        return Ok(None);
    };
    if epoch_of(&mut connection, mode).await?.is_none() {
        return Ok(None);
    }
    let ran: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM timer_rearm WHERE safe_mode_id = $1)")
            .bind(mode.id)
            .fetch_one(&mut *connection)
            .await?;
    if ran {
        return Ok(None);
    }
    let executions: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT execution_id, key_id FROM work_plan_execution \
         WHERE status IN ('planned', 'active', 'suspended') ORDER BY execution_id",
    )
    .fetch_all(&mut *connection)
    .await?;
    drop(connection);
    // NOTE: docs/architecture.md section 8.5: a group execution's records are sealed under each patient's key, which the keyring opens.
    let ring = Keyring::opening(pool.clone(), std::sync::Arc::clone(kek));
    let mut timers = 0_usize;
    for (execution_id, key_id) in &executions {
        let key = match key_id {
            Some(key_id) => Some(subject::key_by_id(pool, *key_id, kek).await?),
            None => None,
        };
        let mut tx = pool.begin().await?;
        let armed = match &key {
            Some(None) => crate::timer::rearm(&mut tx, *execution_id, &[])
                .await
                .map_err(RearmError::from)?
                .len(),
            Some(Some(key)) => {
                rearm::execution(&mut tx, *execution_id, Some(key), Held::Refused).await?
            }
            None => {
                let keys = Keys::new(None, Some(&ring));
                rearm::execution(&mut tx, *execution_id, keys, Held::Refused).await?
            }
        };
        tx.commit().await?;
        timers = timers.saturating_add(armed);
    }
    let rearmed = Rearmed {
        executions: i64::try_from(executions.len()).map_err(RecoveryError::Count)?,
        timers: i64::try_from(timers).map_err(RecoveryError::Count)?,
    };
    sqlx::query(
        "INSERT INTO timer_rearm (safe_mode_id, executions, timers) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING",
    )
    .bind(mode.id)
    .bind(rearmed.executions)
    .bind(rearmed.timers)
    .execute(pool)
    .await?;
    Ok(Some(rearmed))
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
    /// What the recomputation of the timers did, `None` before it ran.
    pub rearmed: Option<Rearmed>,
    /// The artefact uploads the replay refused because the CDR now serves
    /// one of their templates with another hash, by content hash: a
    /// deployment that names one serves nothing (section 25.1, step 2).
    pub changed_opt_artefacts: Vec<[u8; 32]>,
    /// The executions the recovery found lost.
    pub lost_executions: Vec<Uuid>,
    /// The outbox rows a fork record superseded.
    pub superseded: Vec<Superseded>,
    /// The gaps of the journal accepted since safe mode was entered.
    pub accepted_gaps: Vec<AcceptedGap>,
    /// The last reading of the whole sink, `None` before the first.
    pub sink_read: Option<SinkRead>,
}

/// What a reading of the whole sink found for the lift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkRead {
    /// The sink's highest journal entry then, `None` for an empty sink.
    pub highest: Option<i64>,
    /// Why it refuses the lift, when it does.
    pub refusal: Option<String>,
}

/// A gap of the journal a person accepted with `journal accept-gap`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedGap {
    /// The acceptance's sequence.
    pub seq: i64,
    /// Who accepted it, as typed.
    pub accepted_by: String,
    /// Why.
    pub reason: String,
    /// From when nothing says what was erased, RFC 3339 in UTC, when the sink
    /// lacked entries.
    pub silent_from: Option<String>,
}

/// Returns the gaps accepted at or after the entry `since`, in order.
async fn accepted_gaps(
    connection: &mut PgConnection,
    since: i64,
) -> Result<Vec<AcceptedGap>, RecoveryError> {
    let rows: Vec<(i64, String, String, Option<String>)> = sqlx::query_as(
        "SELECT seq, body ->> 'accepted_by', body ->> 'reason', body ->> 'silent_from' FROM ( \
           SELECT seq, convert_from(entry, 'UTF8')::jsonb -> 'entry' AS body FROM journal_outbox \
           WHERE superseded_by IS NULL AND signing_role = 'signer' AND seq >= $1) signed \
         WHERE body ->> 'type' = $2 ORDER BY seq",
    )
    .bind(since)
    .bind(crate::journal::EntryType::GapAccepted.name())
    .fetch_all(&mut *connection)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(seq, accepted_by, reason, silent_from)| AcceptedGap {
            seq,
            accepted_by,
            reason,
            silent_from,
        })
        .collect())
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

/// Returns the last reading of the whole sink in the safe mode
/// `safe_mode_id`.
async fn sink_read(
    connection: &mut PgConnection,
    safe_mode_id: i64,
) -> Result<Option<SinkRead>, RecoveryError> {
    Ok(sqlx::query_as::<_, (Option<i64>, Option<String>)>(
        "SELECT highest_seq, refusal FROM sink_reading WHERE safe_mode_id = $1",
    )
    .bind(safe_mode_id)
    .fetch_optional(&mut *connection)
    .await?
    .map(|(highest, refusal)| SinkRead { highest, refusal }))
}

/// Returns what the recomputation of the timers of the safe mode
/// `safe_mode_id` did, `None` before it ran.
async fn rearmed(
    connection: &mut PgConnection,
    safe_mode_id: i64,
) -> Result<Option<Rearmed>, RecoveryError> {
    Ok(sqlx::query_as::<_, (i64, i64)>(
        "SELECT executions, timers FROM timer_rearm WHERE safe_mode_id = $1",
    )
    .bind(safe_mode_id)
    .fetch_optional(&mut *connection)
    .await?
    .map(|(executions, timers)| Rearmed { executions, timers }))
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
    let replayed = crate::journal::safe_mode::replayed(&mut connection, mode).await?;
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
    let rearmed = rearmed(&mut connection, mode.id).await?;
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
        entered_at: Timestamp::from_microsecond(entered_at).map_err(RecoveryError::Instant)?,
        epoch,
        lost_record_signed,
        replayed,
        refused,
        last_published_seq: mode.window_sink_seq,
        erasure_replay_complete,
        erasure_missing,
        erase_events_pending,
        held_commit_points,
        rearmed,
        changed_opt_artefacts,
        lost_executions,
        superseded,
        accepted_gaps: accepted_gaps(&mut connection, mode.journal_seq).await?,
        sink_read: sink_read(&mut connection, mode.id).await?,
    }))
}
