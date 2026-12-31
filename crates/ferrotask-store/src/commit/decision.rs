// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A held commit point's decision: an operator's retry or discard,
//! journaled, and its replay (`docs/architecture.md` section 9.4).

use super::category::{known, owner_kind};
use super::{COMMIT_DECISION, CommitPointError, State, hash32};
use crate::halt::in_force;
use crate::history::{self, Body, Record};
use crate::journal::{Appended, EntryType, JournalSigner, SinkView, append};
use serde_json::value::RawValue;
use sqlx::PgConnection;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// An operator's decision on a held point (section 25.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// The point goes back to `intent` and is committed after the
    /// reconciliation of section 9.4.
    Release,
    /// The point is `discarded` and never committed.
    Discard,
}

impl Decision {
    /// Returns the decision as its journal entry names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Discard => "discard",
        }
    }
}

/// One operator decision on a held point: which, who and why.
#[derive(Debug, Clone, Copy)]
pub struct PointDecision<'a> {
    /// The point.
    pub commit_id: Uuid,
    /// The decision.
    pub decision: Decision,
    /// The subject of the person who decides.
    pub decided_by: &'a str,
    /// Why.
    pub reason: &'a str,
}

/// A commit point decision's journal entry; it names no subject.
#[derive(serde::Serialize, serde::Deserialize)]
struct DecisionEntry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    commit_id: Uuid,
    artefact_hash: String,
    decision: &'a str,
    decided_by: &'a str,
    reason: &'a str,
}

/// Writes `decided` with its journal entry and its history record inside
/// `tx`, checked against `view`, and returns the entry.
///
/// The point must be `held`, and no halt may hold its artefact any more: a
/// decision is taken only after the lift. A release puts the point back in
/// `intent`, due at once; a discard moves it to `discarded`. The caller
/// reconciles a discard by key first, since a point the CDR holds is
/// recorded as committed and never discarded (section 25.10).
///
/// # Errors
///
/// Returns [`CommitPointError::NoReason`] for an empty reason,
/// [`CommitPointError::Unknown`] when no point has the id,
/// [`CommitPointError::NotHeld`] for a point in another state,
/// [`CommitPointError::Halted`] while a halt holds its artefact,
/// [`CommitPointError::Journal`] when the journal refuses the entry, and
/// another [`CommitPointError`] when a statement fails; the caller's
/// transaction then fails and nothing is stored.
pub async fn decide(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    decided: PointDecision<'_>,
) -> Result<Appended, CommitPointError> {
    if decided.reason.trim().is_empty() {
        return Err(CommitPointError::NoReason);
    }
    let row: Option<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT commit_state, artefact_hash FROM commit_point WHERE commit_id = $1 FOR UPDATE",
    )
    .bind(decided.commit_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (state, artefact_hash) = row.ok_or(CommitPointError::Unknown)?;
    if State::parse(&state)? != State::Held {
        return Err(CommitPointError::NotHeld);
    }
    let artefact_hash = hash32(&artefact_hash)?;
    if in_force(tx).await?.halts(&artefact_hash) {
        return Err(CommitPointError::Halted);
    }
    let entry = serde_json::value::to_raw_value(&DecisionEntry {
        kind: EntryType::CommitPointDecision.name(),
        commit_id: decided.commit_id,
        artefact_hash: hex::encode(artefact_hash),
        decision: decided.decision.as_str(),
        decided_by: decided.decided_by,
        reason: decided.reason,
    })
    .map_err(CommitPointError::Entry)?;
    let appended = append(tx, signer, &entry, view).await?;
    apply(tx, &decided, &appended.entry_hash, Taken::Now).await?;
    Ok(appended)
}

/// When an operator took a decision that is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    /// In this transaction.
    Now,
    /// Before the restore whose replay applies it.
    BeforeRestore,
}

/// Applies `decided`, under the journal entry `entry_hash`, to its point
/// and appends its history record.
async fn apply(
    tx: &mut PgConnection,
    decided: &PointDecision<'_>,
    entry_hash: &[u8; 32],
    taken: Taken,
) -> Result<(), CommitPointError> {
    let state = match decided.decision {
        Decision::Release => State::Intent,
        Decision::Discard => State::Discarded,
    };
    let (category, owner): (Option<String>, Option<Uuid>) = sqlx::query_as(concat!(
        "UPDATE commit_point SET commit_state = $2, decided_by = $3, decision_reason = $4, \
         decision_entry = $5, next_attempt_at = clock_timestamp(), \
         updated_at = clock_timestamp(), \
         released_at = CASE WHEN $7 THEN clock_timestamp() END WHERE commit_id = $1 RETURNING ",
        category_column!("6"),
        ", decision_uid"
    ))
    .bind(decided.commit_id)
    .bind(state.as_str())
    .bind(decided.decided_by)
    .bind(decided.reason)
    .bind(entry_hash.as_slice())
    .bind(history::DECISION_RECORD)
    .bind(decided.decision == Decision::Release && taken == Taken::Now)
    .fetch_one(&mut *tx)
    .await?;
    let body = serde_json::to_vec(&DecisionRecord {
        decision: decided.decision.as_str(),
        decided_by: decided.decided_by,
        reason: decided.reason,
        journal_entry: hex::encode(entry_hash),
    })
    .map_err(CommitPointError::Entry)?;
    let data_category = known(category.as_deref())?;
    history::append(
        tx,
        decided.commit_id,
        &Record {
            event_kind: COMMIT_DECISION.to_owned(),
            artefact_kind: owner_kind(owner),
            data_category,
            body: Body::Clear(body),
        },
    )
    .await?;
    Ok(())
}

/// A decision as the point's history keeps it.
#[derive(serde::Serialize)]
struct DecisionRecord<'a> {
    decision: &'a str,
    decided_by: &'a str,
    reason: &'a str,
    journal_entry: String,
}

/// Applies the decision of a replayed journal entry, and returns whether a
/// held point took it.
///
/// The decision applies under its original entry `entry_hash`
/// (`docs/architecture.md` section 25.1, step 2). A point the restore lost
/// or already decided keeps its state, and the entry is recorded.
///
/// # Errors
///
/// Returns [`CommitPointError::Entry`] for an entry that does not read as
/// a decision and another [`CommitPointError`] when a statement fails.
pub async fn replay(
    tx: &mut PgConnection,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, CommitPointError> {
    let read: DecisionEntry<'_> =
        serde_json::from_str(entry.get()).map_err(CommitPointError::Entry)?;
    let decision = match read.decision {
        "release" => Decision::Release,
        "discard" => Decision::Discard,
        _ => return Err(CommitPointError::UnknownState),
    };
    let held: Option<String> =
        sqlx::query_scalar("SELECT commit_state FROM commit_point WHERE commit_id = $1 FOR UPDATE")
            .bind(read.commit_id)
            .fetch_optional(&mut *tx)
            .await?;
    if held.as_deref() != Some(State::Held.as_str()) {
        return Ok(false);
    }
    apply(
        tx,
        &PointDecision {
            commit_id: read.commit_id,
            decision,
            decided_by: read.decided_by,
            reason: read.reason,
        },
        entry_hash,
        Taken::BeforeRestore,
    )
    .await?;
    Ok(true)
}
