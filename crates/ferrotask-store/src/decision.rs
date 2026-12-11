// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Decision records in the history (`docs/architecture.md` section 8.4).
//!
//! Each evaluation writes one decision record. The store keeps it as one
//! history row of event kind [`DECISION_RECORD`], whose body is the record's
//! canonical JSON sealed under the subject's EHR key (section 8.5): the EHR
//! id, the composition version uids and any value snapshots in it then open
//! only while the key exists, and an erasure shreds them with the key. The
//! body is opaque to the store, so a new record shape changes what the
//! engine writes and not how it is stored.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::chain::ORIGIN;
use crate::history::{
    self, ArtefactKind, BODY_COLUMN, Body, DECISION_RECORD, Head, HistoryError, Record,
};
use crate::seal::{Kek, SEAL_ALGORITHM, SealError, SubjectKey};
use crate::subject::{SubjectError, key_by_id};

/// A decision record to write.
#[derive(Clone, Copy)]
pub struct NewRecord<'a> {
    /// The decision record's id, which the API, the worklist and the
    /// explanation endpoint name.
    pub uid: Uuid,
    /// The kind of artefact evaluated.
    pub artefact_kind: ArtefactKind,
    /// The data category the record's retention follows (section 8.1).
    pub data_category: &'a str,
    /// The record as canonical JSON.
    pub body: &'a [u8],
}

impl std::fmt::Debug for NewRecord<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewRecord")
            .field("uid", &self.uid)
            .field("artefact_kind", &self.artefact_kind)
            .field("body_len", &self.body.len())
            .finish_non_exhaustive()
    }
}

/// A decision record write or read that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecisionError {
    /// The record could not be sealed or opened.
    #[error("the decision record could not be sealed or opened")]
    Seal(#[from] SealError),
    /// The history refused the row or its chain.
    #[error(transparent)]
    History(#[from] HistoryError),
    /// The uid already names a chain.
    #[error("a decision record or instance is stored under that id already")]
    Taken,
    /// No decision record is stored under the uid.
    #[error("no decision record is stored under that id")]
    Unknown,
    /// The record is not sealed under the key that reads it.
    #[error("the decision record is not sealed under that key")]
    OtherKey,
    /// The subject key the record is sealed under could not be read.
    #[error("the decision record's subject key could not be read")]
    Subject(#[from] SubjectError),
}

/// Writes `record` inside `tx`, sealed under `subject`, and returns the head
/// of its chain.
///
/// # Errors
///
/// Returns [`DecisionError::Seal`] when sealing fails and
/// [`DecisionError::Taken`] when the uid already names a chain, and
/// [`DecisionError::History`] when the row is refused; the caller's
/// transaction then fails.
pub async fn write(
    tx: &mut PgConnection,
    subject: &SubjectKey,
    record: &NewRecord<'_>,
) -> Result<Head, DecisionError> {
    let row = Record {
        event_kind: DECISION_RECORD.to_owned(),
        artefact_kind: record.artefact_kind,
        data_category: record.data_category.to_owned(),
        body: Body::Sealed {
            key_id: subject.key_id(),
            seal_algorithm: SEAL_ALGORITHM,
            ciphertext: subject.seal(BODY_COLUMN, record.body)?,
        },
    };
    // NOTE: section 8.4 chains the history per instance; each decision record is its
    // own chain under its uid, so a hook evaluation chains too (FerroTASK's own design).
    let head = history::append(tx, record.uid, &row).await?;
    if head.seq != ORIGIN {
        return Err(DecisionError::Taken);
    }
    Ok(head)
}

/// Reads the decision record `uid` and opens it under `subject`, returning
/// its canonical JSON.
///
/// # Errors
///
/// Returns [`DecisionError::Unknown`] when no decision record is stored
/// under `uid`, [`DecisionError::OtherKey`] when it is sealed under another
/// key, [`DecisionError::Seal`] when it does not open, and
/// [`DecisionError::History`] when the read fails.
pub async fn read(
    pool: &PgPool,
    subject: &SubjectKey,
    uid: Uuid,
) -> Result<Zeroizing<Vec<u8>>, DecisionError> {
    let rows = history::rows(pool, uid).await?;
    let row = rows
        .iter()
        .find(|row| row.event_kind == DECISION_RECORD)
        .ok_or(DecisionError::Unknown)?;
    let (Some(key_id), Some(algorithm)) = (row.key_id, row.seal_algorithm.as_deref()) else {
        return Err(DecisionError::OtherKey);
    };
    if key_id != subject.key_id() {
        return Err(DecisionError::OtherKey);
    }
    Ok(subject.open(BODY_COLUMN, algorithm, &row.body)?)
}

/// Reads the decision record `uid` and opens it under the subject key it
/// is sealed under, returning its canonical JSON; `None` when no record is
/// stored under `uid` or an erasure shredded its key.
///
/// # Errors
///
/// Returns [`DecisionError::Subject`] when the key cannot be read,
/// [`DecisionError::OtherKey`] for a record sealed under no key,
/// [`DecisionError::Seal`] when it does not open, and
/// [`DecisionError::History`] when the read fails.
pub async fn open(
    pool: &PgPool,
    uid: Uuid,
    kek: &Kek,
) -> Result<Option<Zeroizing<Vec<u8>>>, DecisionError> {
    let rows = history::rows(pool, uid).await?;
    let Some(row) = rows.iter().find(|row| row.event_kind == DECISION_RECORD) else {
        return Ok(None);
    };
    let (Some(key_id), Some(algorithm)) = (row.key_id, row.seal_algorithm.as_deref()) else {
        return Err(DecisionError::OtherKey);
    };
    let Some(subject) = key_by_id(pool, key_id, kek).await? else {
        return Ok(None);
    };
    Ok(Some(subject.open(BODY_COLUMN, algorithm, &row.body)?))
}
