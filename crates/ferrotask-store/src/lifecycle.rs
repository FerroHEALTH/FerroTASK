// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A stored Task Planning definition's lifecycle move, the PROC 2.0.0
//! draft's `set_lifecycle_state`, with its signed journal entry and its
//! replay (`docs/architecture.md` sections 8.1 and 25.1).
//!
//! A stored definition is keyed by its content hash and never changes, so
//! its state after a move is a row of its own: the latest row, or the
//! state its description states while it has none. The two moves the draft
//! makes on a loaded definition both end in a state no move leaves
//! (`deprecated`, `rejected`), so a second move is refused; the caller
//! checks the move from the description's state. No specification governs
//! where the state is kept: FerroTASK's own design.

use std::collections::BTreeMap;

use serde_json::value::RawValue;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::artefact::{ArtefactError, lock};
use crate::journal::{EntryType, JournalSigner, SinkView, append};

/// A lifecycle move of a stored definition.
#[derive(Debug, Clone, Copy)]
pub struct Move<'a> {
    /// The definition's content hash.
    pub artefact: &'a [u8; 32],
    /// The state it moves to, `deprecated` or `rejected`.
    pub state: &'a str,
    /// Who moves it.
    pub set_by: &'a str,
}

/// The `lifecycle_state` entry of the control-plane journal.
#[derive(serde::Serialize, serde::Deserialize)]
struct LifecycleEntry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    artefact: String,
    state: &'a str,
    set_by: &'a str,
}

/// Returns the state the latest move of `artefact` set, `None` before any.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails.
pub async fn moved(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
) -> Result<Option<String>, ArtefactError> {
    Ok(sqlx::query_scalar(
        "SELECT state FROM artefact_lifecycle WHERE artefact_hash = $1 \
         ORDER BY lifecycle_id DESC LIMIT 1",
    )
    .bind(artefact.as_slice())
    .fetch_optional(conn)
    .await?)
}

/// Returns the latest move of every stored artefact that has one, by its
/// content hash.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails.
pub async fn moves(conn: &mut PgConnection) -> Result<BTreeMap<Vec<u8>, String>, ArtefactError> {
    let rows: Vec<(Vec<u8>, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (artefact_hash) artefact_hash, state FROM artefact_lifecycle \
         ORDER BY artefact_hash, lifecycle_id DESC",
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Returns the lifecycle state the stored artefact `artefact` is in: its
/// latest move, or the state its canonical form `canonical` declares while
/// it has none, empty when it declares none.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails and
/// [`ArtefactError::Description`] when `canonical` does not read.
pub async fn state(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
    canonical: &[u8],
) -> Result<String, ArtefactError> {
    effective(moved(conn, artefact).await?, canonical)
}

/// Returns the lifecycle state of an artefact whose latest move set
/// `moved`, `None` before any, and whose canonical form is `canonical`:
/// the move, or the state the form declares, empty when it declares none.
///
/// # Errors
///
/// Returns [`ArtefactError::Description`] when `canonical` does not read.
pub fn effective(moved: Option<String>, canonical: &[u8]) -> Result<String, ArtefactError> {
    #[derive(serde::Deserialize)]
    struct Head {
        description: Option<Description>,
    }
    #[derive(serde::Deserialize)]
    struct Description {
        lifecycle_state: Option<String>,
    }
    if let Some(moved) = moved {
        return Ok(moved);
    }
    let head: Head = serde_json::from_slice(canonical).map_err(ArtefactError::Description)?;
    Ok(head
        .description
        .and_then(|description| description.lifecycle_state)
        .unwrap_or_default())
}

/// Records `change` inside `tx` and returns the entry's sequence.
///
/// # Errors
///
/// Returns [`ArtefactError::Unknown`] for a hash the store does not hold,
/// [`ArtefactError::LifecycleMoved`] when the definition was moved before,
/// a [`ArtefactError::Journal`] when the journal refuses the change, and
/// [`ArtefactError::Store`] when a statement fails.
pub async fn set(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    change: &Move<'_>,
) -> Result<i64, ArtefactError> {
    lock(tx, change.artefact, true).await?;
    let known: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM artefact WHERE content_hash = $1)")
            .bind(change.artefact.as_slice())
            .fetch_one(&mut **tx)
            .await?;
    if !known {
        return Err(ArtefactError::Unknown);
    }
    if moved(tx, change.artefact).await?.is_some() {
        return Err(ArtefactError::LifecycleMoved);
    }
    let entry = serde_json::value::to_raw_value(&LifecycleEntry {
        kind: EntryType::LifecycleState.name(),
        artefact: hex::encode(change.artefact),
        state: change.state,
        set_by: change.set_by,
    })
    .map_err(ArtefactError::Entry)?;
    let written = append(tx, signer, &entry, view).await?;
    insert(tx, change, &written.entry_hash).await?;
    Ok(written.seq)
}

async fn insert(
    conn: &mut PgConnection,
    change: &Move<'_>,
    entry_hash: &[u8; 32],
) -> Result<(), ArtefactError> {
    sqlx::query(
        "INSERT INTO artefact_lifecycle (artefact_hash, state, set_by, journal_entry) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(change.artefact.as_slice())
    .bind(change.state)
    .bind(change.set_by)
    .bind(entry_hash.as_slice())
    .execute(conn)
    .await?;
    Ok(())
}

/// Records again the move a replayed `lifecycle_state` entry names.
///
/// It applies under the original entry `entry_hash` and returns whether it
/// recorded: only on a definition the restored store holds and has not
/// moved.
///
/// # Errors
///
/// Returns [`ArtefactError::Entry`] or [`ArtefactError::ArtefactHash`] for
/// an entry that does not read, and [`ArtefactError::Store`] when a
/// statement fails.
pub async fn replay(
    conn: &mut PgConnection,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, ArtefactError> {
    let read: LifecycleEntry<'_> =
        serde_json::from_str(entry.get()).map_err(ArtefactError::Entry)?;
    let artefact: [u8; 32] = hex::decode(&read.artefact)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(ArtefactError::ArtefactHash)?;
    lock(conn, &artefact, true).await?;
    let known: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM artefact WHERE content_hash = $1)")
            .bind(artefact.as_slice())
            .fetch_one(&mut *conn)
            .await?;
    if !known || moved(conn, &artefact).await?.is_some() {
        return Ok(false);
    }
    insert(
        conn,
        &Move {
            artefact: &artefact,
            state: read.state,
            set_by: read.set_by,
        },
        entry_hash,
    )
    .await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DECLARED: &[u8] = br#"{"description":{"lifecycle_state":"published"}}"#;

    #[test]
    fn a_move_is_the_state_whatever_the_form_declares() {
        assert_eq!(
            "deprecated",
            effective(Some("deprecated".to_owned()), DECLARED).unwrap()
        );
    }

    #[test]
    fn without_a_move_the_state_is_the_declared_one() {
        assert_eq!("published", effective(None, DECLARED).unwrap());
    }

    #[test]
    fn a_form_that_declares_no_state_is_in_none() {
        assert_eq!("", effective(None, br#"{"description":{}}"#).unwrap());
    }

    #[test]
    fn a_form_that_does_not_read_is_refused() {
        assert!(matches!(
            effective(None, b"not json"),
            Err(ArtefactError::Description(_))
        ));
    }
}
