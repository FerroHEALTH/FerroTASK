// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An operator's retry of a point in `commit pending`, journaled
//! (`docs/architecture.md` section 25.8).

use super::{CommitPointError, State, hash32};
use crate::journal::{Appended, EntryType, JournalSigner, SinkView, append};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// A retry's journal entry; it names no subject, and the entry's frame
/// carries its time. A replay changes no point: the retry decided nothing.
#[derive(serde::Serialize)]
struct RetryEntry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    commit_id: Uuid,
    artefact_hash: String,
    retried_by: &'a str,
}

/// Makes the point `commit_id` due now for the person `retried_by`, with
/// its journal entry inside `tx`, checked against `view`, and returns the
/// entry.
///
/// The point keeps its state until the commit lane attempts it, which asks
/// the CDR for its key first.
///
/// # Errors
///
/// Returns [`CommitPointError::Unknown`] when no point has the id,
/// [`CommitPointError::NotPending`] for a point in any state but `commit
/// pending`, [`CommitPointError::Journal`] when the journal refuses the
/// entry, and another [`CommitPointError`] when a statement fails; the
/// caller's transaction then fails and nothing is stored.
pub async fn retry_now(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    (commit_id, retried_by): (Uuid, &str),
) -> Result<Appended, CommitPointError> {
    let row: Option<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT commit_state, artefact_hash FROM commit_point WHERE commit_id = $1 FOR UPDATE",
    )
    .bind(commit_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (state, artefact_hash) = row.ok_or(CommitPointError::Unknown)?;
    if State::parse(&state)? != State::CommitPending {
        return Err(CommitPointError::NotPending);
    }
    let entry = serde_json::value::to_raw_value(&RetryEntry {
        kind: EntryType::CommitPointRetry.name(),
        commit_id,
        artefact_hash: hex::encode(hash32(&artefact_hash)?),
        retried_by,
    })
    .map_err(CommitPointError::Entry)?;
    let appended = append(tx, signer, &entry, view).await?;
    sqlx::query(
        "UPDATE commit_point SET next_attempt_at = clock_timestamp(), \
         updated_at = clock_timestamp() WHERE commit_id = $1",
    )
    .bind(commit_id)
    .execute(&mut **tx)
    .await?;
    Ok(appended)
}
