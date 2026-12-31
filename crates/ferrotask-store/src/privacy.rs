// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The privacy role's control-plane journal entries (`docs/architecture.md`
//! section 8.5, "The control-plane journal").
//!
//! Each privacy-role erasure request, each confirmation and dismissal of a
//! candidate, and the completion of `erasure replay` commits its entry
//! under the privacy journal key in the change's own transaction. An entry
//! names the EHR's random `subject_key` id and no EHR id, HMAC or other
//! digest of one, so it resolves to nothing once the key is destroyed. No
//! specification governs this: our own design.

use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::journal::{Appended, EntryType, JournalError, JournalSigner, SinkView, append};

/// The journal key and sink view a privacy-role change is committed under.
#[derive(Clone, Copy)]
pub struct Journal<'a> {
    /// The privacy journal key.
    pub signer: &'a dyn JournalSigner,
    /// What the command last read of the sink.
    pub view: SinkView,
}

impl std::fmt::Debug for Journal<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Journal")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

/// A privacy-role change that failed; its transaction then commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PrivacyError {
    /// A statement failed.
    #[error("a privacy statement failed")]
    Store(#[from] sqlx::Error),
    /// The journal refused the change.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The entry could not be encoded.
    #[error("a privacy journal entry could not be encoded")]
    Entry(#[source] serde_json::Error),
    /// No undecided candidate has this id.
    #[error("no undecided erasure candidate has this id")]
    NoCandidate,
}

/// Where an erasure request came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The controller's Art 17 request through `erasure run --ehr`.
    PrivacyRequest,
    /// A candidate the privacy role confirmed.
    ConfirmedCandidate,
}

impl Origin {
    const fn name(self) -> &'static str {
        match self {
            Self::PrivacyRequest => "privacy_request",
            Self::ConfirmedCandidate => "confirmed_candidate",
        }
    }
}

/// Encodes `entry` and appends it under `journal`.
async fn journal_entry<T: serde::Serialize>(
    tx: &mut Transaction<'_, Postgres>,
    journal: Journal<'_>,
    entry: &T,
) -> Result<Appended, PrivacyError> {
    let raw = serde_json::value::to_raw_value(entry).map_err(PrivacyError::Entry)?;
    Ok(append(tx, journal.signer, &raw, journal.view).await?)
}

/// An erasure request's entry.
#[derive(serde::Serialize)]
struct RequestEntry {
    #[serde(rename = "type")]
    kind: &'static str,
    key_id: Uuid,
    origin: &'static str,
}

/// Queues the erasure of the subject whose key is `key_id`, from `origin`,
/// with its privacy journal entry inside `tx`.
///
/// # Errors
///
/// Returns [`PrivacyError::Journal`] when the journal refuses the change, a
/// sink outage and a key that is not the privacy key among them, and
/// [`PrivacyError::Store`] when the insert fails.
pub async fn request(
    tx: &mut Transaction<'_, Postgres>,
    journal: Journal<'_>,
    key_id: Uuid,
    origin: Origin,
) -> Result<Appended, PrivacyError> {
    let appended = requested(tx, journal, key_id, origin).await?;
    queue(tx, key_id, origin, &appended).await?;
    Ok(appended)
}

/// Writes the privacy journal entry of a request to erase the subject whose
/// key is `key_id` inside `tx`, and queues nothing.
pub(crate) async fn requested(
    tx: &mut Transaction<'_, Postgres>,
    journal: Journal<'_>,
    key_id: Uuid,
    origin: Origin,
) -> Result<Appended, PrivacyError> {
    let entry = RequestEntry {
        kind: EntryType::ErasureRequest.name(),
        key_id,
        origin: origin.name(),
    };
    journal_entry(tx, journal, &entry).await
}

async fn queue(
    tx: &mut PgConnection,
    key_id: Uuid,
    origin: Origin,
    appended: &Appended,
) -> Result<(), PrivacyError> {
    sqlx::query("INSERT INTO erasure_request (key_id, origin, journal_entry) VALUES ($1, $2, $3)")
        .bind(key_id)
        .bind(origin.name())
        .bind(appended.entry_hash.as_slice())
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// A candidate decision's entry.
#[derive(serde::Serialize)]
struct DecisionEntry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    candidate_id: i64,
    key_id: Uuid,
    decided_by: &'a str,
    confirm_reference: Option<&'a str>,
    reason: Option<&'a str>,
}

/// One decision on a candidate.
#[derive(Debug, Clone, Copy)]
pub enum Decision<'a> {
    /// Confirmed, citing the CDR's reference; the erasure is queued.
    Confirmed {
        /// The CDR reference the confirmation cites.
        cdr_reference: &'a str,
    },
    /// Dismissed, with its reason.
    Dismissed {
        /// Why.
        reason: &'a str,
    },
}

/// Decides the undecided candidate `candidate_id` for `decided_by` with its
/// privacy journal entry inside `tx`; a confirmation also queues the
/// subject's erasure under the same entry.
///
/// # Errors
///
/// Returns [`PrivacyError::NoCandidate`] when no undecided candidate has
/// this id, [`PrivacyError::Journal`] when the journal refuses the change,
/// and [`PrivacyError::Store`] when a statement fails.
pub async fn decide(
    tx: &mut Transaction<'_, Postgres>,
    journal: Journal<'_>,
    candidate_id: i64,
    decided_by: &str,
    decision: Decision<'_>,
) -> Result<Appended, PrivacyError> {
    let key_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT key_id FROM erasure_candidate WHERE candidate_id = $1 AND decision IS NULL FOR UPDATE",
    )
    .bind(candidate_id)
    .fetch_optional(&mut **tx)
    .await?;
    let key_id = key_id.ok_or(PrivacyError::NoCandidate)?;
    let (kind, state, confirm_reference, reason) = match decision {
        Decision::Confirmed { cdr_reference } => (
            EntryType::CandidateConfirmed,
            "confirmed",
            Some(cdr_reference),
            None,
        ),
        Decision::Dismissed { reason } => (
            EntryType::CandidateDismissed,
            "dismissed",
            None,
            Some(reason),
        ),
    };
    let appended = journal_entry(
        tx,
        journal,
        &DecisionEntry {
            kind: kind.name(),
            candidate_id,
            key_id,
            decided_by,
            confirm_reference,
            reason,
        },
    )
    .await?;
    sqlx::query(
        "UPDATE erasure_candidate SET decision = $2, decided_by = $3, decided_at = clock_timestamp(), \
         confirm_reference = $4, reason = $5, decision_journal_entry = $6 WHERE candidate_id = $1",
    )
    .bind(candidate_id)
    .bind(state)
    .bind(decided_by)
    .bind(confirm_reference)
    .bind(reason)
    .bind(appended.entry_hash.as_slice())
    .execute(&mut **tx)
    .await?;
    if let Decision::Confirmed { .. } = decision {
        queue(tx, key_id, Origin::ConfirmedCandidate, &appended).await?;
    }
    Ok(appended)
}

/// The completion entry of `erasure replay`.
#[derive(serde::Serialize)]
struct ReplayEntry {
    #[serde(rename = "type")]
    kind: &'static str,
    safe_mode_id: i64,
    erased: usize,
}

/// Commits the entry that `erasure replay` is complete for the safe mode
/// `safe_mode_id`, having erased `erased` subjects, inside `tx`.
///
/// # Errors
///
/// Returns [`PrivacyError::Journal`] when the journal refuses the change.
pub async fn replay_complete(
    tx: &mut Transaction<'_, Postgres>,
    journal: Journal<'_>,
    safe_mode_id: i64,
    erased: usize,
) -> Result<Appended, PrivacyError> {
    journal_entry(
        tx,
        journal,
        &ReplayEntry {
            kind: EntryType::ErasureReplayComplete.name(),
            safe_mode_id,
            erased,
        },
    )
    .await
}
