// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal's statement of a commit that was in flight when its subject
//! was erased (`docs/architecture.md` section 8.5, "A commit in flight").
//!
//! The erasure deleted the point, so the statement names its random id and
//! nothing else of the patient. No specification governs this: our own
//! design.

use sqlx::PgPool;
use uuid::Uuid;

use super::CommitPointError;
use crate::journal::{Appended, EntryType, JournalSigner, SinkView, append};

/// What is known of the composition whose point was erased.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reached {
    /// The CDR answered that it holds the composition.
    Yes,
    /// The CDR gave no answer that says whether it does.
    Unknown,
}

impl Reached {
    /// Returns it as the entry names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::Unknown => "unknown",
        }
    }
}

/// The statement as a journal entry.
#[derive(serde::Serialize)]
struct ErasedEntry {
    #[serde(rename = "type")]
    kind: &'static str,
    commit_id: Uuid,
    reached_cdr: &'static str,
}

/// Journals that the commit of the erased point `commit_id` `reached` the
/// CDR, in a transaction of its own.
///
/// # Errors
///
/// Returns [`CommitPointError::Journal`] when the journal refuses the entry
/// and [`CommitPointError::Store`] when the commit fails.
pub async fn journal(
    pool: &PgPool,
    signer: &dyn JournalSigner,
    view: SinkView,
    commit_id: Uuid,
    reached: Reached,
) -> Result<Appended, CommitPointError> {
    let entry = serde_json::value::to_raw_value(&ErasedEntry {
        kind: EntryType::CommitAfterErasure.name(),
        commit_id,
        reached_cdr: reached.as_str(),
    })
    .map_err(CommitPointError::Entry)?;
    let mut tx = pool.begin().await?;
    let appended = append(&mut tx, signer, &entry, view).await?;
    tx.commit().await?;
    Ok(appended)
}
