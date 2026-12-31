// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask erasure replay`, the privacy role's step 3 of the recovery of
//! a restore (`docs/architecture.md` sections 8.5 and 25.1).
//!
//! Once the journal replay of step 2 has written the replay window's
//! entries, the privacy role re-applies the window's erasure entries: each
//! privacy-role request and candidate confirmation queues its subject's
//! erasure again under its original entry, each decision decides its
//! candidate when the restored store holds it undecided, and each feed
//! `erase` request the replay queued stands. Each erasure the whole sink names,
//! from any time, is queued too when the store holds its subject key. An entry whose subject key the
//! restored store does not hold is recorded in `erasure_replay_missing`, so
//! the restore report lists it and the privacy role can make the request
//! again by EHR id. The queue is then drained as `erasure run --pending`
//! drains it, and the completion is journalled under the privacy journal
//! key, once per safe mode. No specification governs this: our own design.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::erasure::{self, Erasure, ErasureError};
use crate::journal::lift::Named;
use crate::journal::safe_mode::{SafeMode, replayed, safe_mode};
use crate::journal::{EntryType, Frame, JournalError};
use crate::privacy::{Journal, PrivacyError, replay_complete};

/// An erasure replay that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ErasureReplayError {
    /// A statement failed.
    #[error("an erasure replay statement failed")]
    Store(#[from] sqlx::Error),
    /// The journal could not be read or refused the completion.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The completion entry was refused.
    #[error(transparent)]
    Privacy(#[from] PrivacyError),
    /// An erasure failed; the ones before it stay done.
    #[error(transparent)]
    Erasure(#[from] ErasureError),
    /// `erasure replay` runs only in safe mode.
    #[error("the store is not in safe mode")]
    NotInSafeMode,
    /// The journal replay of step 2 is not complete.
    #[error(
        "the journal replay of safe mode is not complete; `ferrotask restore-report` says what it waits for"
    )]
    ReplayPending,
    /// This safe mode's erasure replay is complete already.
    #[error("the erasure replay of this safe mode is complete")]
    Complete,
    /// An erasure entry of the window does not read.
    #[error("the erasure entry at {seq} does not read")]
    Entry {
        /// Its sequence.
        seq: i64,
        /// Why.
        #[source]
        source: serde_json::Error,
    },
}

/// What one erasure replay did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Replayed {
    /// The erasures queued again from the window's requests and
    /// confirmations.
    pub requeued: usize,
    /// The candidates decided again from the window's dismissals.
    pub dismissed: usize,
    /// The window's erasure entries whose subject key the store does not
    /// hold, by sequence.
    pub missing: Vec<(i64, Uuid)>,
    /// The subjects the drained queue erased.
    pub erased: Vec<Uuid>,
    /// The completion entry's sequence.
    pub completion: i64,
}

/// An erasure entry of the window, as its `type` and fields read.
#[derive(serde::Deserialize)]
struct WindowEntry {
    #[serde(rename = "type")]
    kind: String,
    key_id: Option<Uuid>,
    origin: Option<String>,
    candidate_id: Option<i64>,
    decided_by: Option<String>,
    reason: Option<String>,
    confirm_reference: Option<String>,
}

/// Returns whether the store holds the subject key `key_id`.
async fn held(tx: &mut PgConnection, key_id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT FROM subject_key WHERE key_id = $1)")
        .bind(key_id)
        .fetch_one(&mut *tx)
        .await
}

/// Queues the erasure of `key_id` from `origin` under the entry `hash`,
/// unless the entry queued it already.
async fn requeue(
    tx: &mut PgConnection,
    key_id: Uuid,
    origin: &str,
    hash: &[u8],
) -> Result<bool, sqlx::Error> {
    let queued = sqlx::query(
        "INSERT INTO erasure_request (key_id, origin, journal_entry) \
         SELECT $1, $2, $3 WHERE NOT EXISTS ( \
           SELECT FROM erasure_request WHERE journal_entry = $3 AND key_id = $1)",
    )
    .bind(key_id)
    .bind(origin)
    .bind(hash)
    .execute(&mut *tx)
    .await?;
    Ok(queued.rows_affected() == 1)
}

/// Re-applies the erasure entries of `mode`'s replay window inside `tx`.
async fn reapply(tx: &mut PgConnection, mode: SafeMode) -> Result<Replayed, ErasureReplayError> {
    let rows: Vec<(i64, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT seq, entry_hash, entry FROM journal_outbox \
         WHERE superseded_by IS NULL AND seq > $1 AND seq <= $2 \
           AND signing_role IN ('privacy', 'application') ORDER BY seq",
    )
    .bind(mode.window_store_seq)
    .bind(mode.window_sink_seq)
    .fetch_all(&mut *tx)
    .await?;
    let mut replayed = Replayed::default();
    for (seq, hash, frame) in rows {
        let read = serde_json::from_slice::<Frame<'_>>(&frame)
            .and_then(|frame| serde_json::from_str::<WindowEntry>(frame.entry.get()))
            .map_err(|source| ErasureReplayError::Entry { seq, source })?;
        let origin = match read.kind.as_str() {
            "erasure_request" => read.origin.as_deref().unwrap_or("privacy_request"),
            "candidate_confirmed" => "confirmed_candidate",
            "erasure_request_event" => "cdr_erase_event",
            "candidate_dismissed" => {
                let decided = sqlx::query(
                    "UPDATE erasure_candidate SET decision = 'dismissed', decided_by = $2, \
                     decided_at = clock_timestamp(), reason = $3, decision_journal_entry = $4 \
                     WHERE candidate_id = $1 AND decision IS NULL",
                )
                .bind(read.candidate_id)
                .bind(read.decided_by.as_deref())
                .bind(read.reason.as_deref())
                .bind(hash.as_slice())
                .execute(&mut *tx)
                .await?;
                replayed.dismissed = replayed
                    .dismissed
                    .saturating_add(usize::try_from(decided.rows_affected()).unwrap_or(0));
                continue;
            }
            _ => continue,
        };
        if read.kind == "candidate_confirmed" {
            sqlx::query(
                "UPDATE erasure_candidate SET decision = 'confirmed', decided_by = $2, \
                 decided_at = clock_timestamp(), confirm_reference = $3, decision_journal_entry = $4 \
                 WHERE candidate_id = $1 AND decision IS NULL",
            )
            .bind(read.candidate_id)
            .bind(read.decided_by.as_deref())
            .bind(read.confirm_reference.as_deref())
            .bind(hash.as_slice())
            .execute(&mut *tx)
            .await?;
        }
        let Some(key_id) = read.key_id else {
            continue;
        };
        if !held(tx, key_id).await? {
            sqlx::query(
                "INSERT INTO erasure_replay_missing (safe_mode_id, seq, key_id) VALUES ($1, $2, $3) \
                 ON CONFLICT DO NOTHING",
            )
            .bind(mode.id)
            .bind(seq)
            .bind(key_id)
            .execute(&mut *tx)
            .await?;
            replayed.missing.push((seq, key_id));
            continue;
        }
        if requeue(tx, key_id, origin, &hash).await? {
            replayed.requeued = replayed.requeued.saturating_add(1);
        }
    }
    Ok(replayed)
}

/// Runs `erasure replay` for the safe mode in effect under `journal`, the
/// privacy journal key.
///
/// It re-applies the window's erasure entries, queues each erasure of `named`,
/// those the whole sink holds, whose key the store holds, drains the queue,
/// and journals the completion.
///
/// # Errors
///
/// Returns [`ErasureReplayError::NotInSafeMode`] outside safe mode,
/// [`ErasureReplayError::ReplayPending`] before the journal replay,
/// [`ErasureReplayError::Complete`] when it ran for this safe mode
/// and the store holds no key of `named`, and
/// another [`ErasureReplayError`] when the store, an erasure or the journal
/// refuses.
pub async fn erasure_replay(
    pool: &PgPool,
    journal: Journal<'_>,
    named: &[Named],
) -> Result<Replayed, ErasureReplayError> {
    let mut tx = pool.begin().await?;
    let mode = safe_mode(&mut tx)
        .await?
        .ok_or(ErasureReplayError::NotInSafeMode)?;
    if !replayed(&mut tx, mode).await? {
        return Err(ErasureReplayError::ReplayPending);
    }
    let complete: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM journal_outbox WHERE superseded_by IS NULL AND seq > $1 \
         AND signing_role = 'privacy' \
         AND convert_from(entry, 'UTF8')::jsonb -> 'entry' ->> 'type' = 'erasure_replay_complete')",
    )
    .bind(mode.journal_seq)
    .fetch_one(&mut *tx)
    .await?;
    let mut held_keys = Vec::new();
    for erasure in named {
        if held(&mut tx, erasure.key_id).await? {
            held_keys.push(erasure);
        }
    }
    if complete && held_keys.is_empty() {
        return Err(ErasureReplayError::Complete);
    }
    let mut replayed = reapply(&mut tx, mode).await?;
    for erasure in held_keys {
        let origin = match erasure.kind {
            EntryType::CandidateConfirmed => "confirmed_candidate",
            EntryType::ErasureRequestFromEvent => "cdr_erase_event",
            _ => "privacy_request",
        };
        if requeue(&mut tx, erasure.key_id, origin, &erasure.entry_hash).await? {
            replayed.requeued = replayed.requeued.saturating_add(1);
        }
    }
    tx.commit().await?;
    replayed.erased = erasure::erase_pending(pool)
        .await?
        .into_iter()
        .filter_map(|(key_id, outcome)| match outcome {
            Erasure::Erased { .. } => Some(key_id),
            Erasure::NoSubjectKey => None,
        })
        .collect();
    let mut tx = pool.begin().await?;
    let appended = replay_complete(&mut tx, journal, mode.id, replayed.erased.len()).await?;
    tx.commit().await?;
    replayed.completion = appended.seq;
    Ok(replayed)
}
