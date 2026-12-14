// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One entry of an execution's history as `read_history` answers with it.
//!
//! It is the event's stored JSON, answered as it was written with no decode
//! and no re-encode, its opened plaintext kept in a zeroizing buffer, or
//! the placeholder of one sealed under an erased subject's key
//! (`docs/architecture.md` section 8.5). No specification governs the
//! placeholder: our own design.

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_store::history::Row;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::subject;
use serde::Serialize;
use serde_json::value::RawValue;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::api::error::ApiError;
use crate::api::{Api, Principal};
use crate::worklist::reads::{self, Readable as _};

/// An event the caller may see, as its row stores its JSON, or the
/// placeholder of an erased one.
pub enum Entry {
    /// An event the caller may see: its canonical JSON, opened.
    Event(Zeroizing<Vec<u8>>),
    /// An event whose subject was erased: its sequence, class and time.
    Erased(Placeholder),
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Event(_) => f.write_str("Event"),
            Self::Erased(placeholder) => f.debug_tuple("Erased").field(placeholder).finish(),
        }
    }
}

/// An entry as it is written into an answer: the event's stored JSON
/// borrowed as it is, or the placeholder.
#[derive(Serialize)]
#[serde(untagged)]
pub enum Shown<'a> {
    /// The event's stored JSON.
    Event(&'a RawValue),
    /// The placeholder of an erased event.
    Erased(&'a Placeholder),
}

impl std::fmt::Debug for Shown<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Event(_) => f.write_str("Event"),
            Self::Erased(placeholder) => f.debug_tuple("Erased").field(placeholder).finish(),
        }
    }
}

impl Entry {
    /// The entry as it is written into an answer, its stored JSON borrowed.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError`] for a stored body that is no JSON.
    pub fn shown(&self) -> Result<Shown<'_>, ApiError> {
        match self {
            Self::Event(body) => serde_json::from_slice(body)
                .map(Shown::Event)
                .map_err(|error| ApiError::store(&error)),
            Self::Erased(placeholder) => Ok(Shown::Erased(placeholder)),
        }
    }
}

/// The placeholder of an event sealed under an erased subject's key, which
/// carries no payload.
#[derive(Debug, Serialize)]
pub struct Placeholder {
    #[serde(rename = "_type")]
    kind: String,
    sequence: i64,
    time: String,
    erased: bool,
}

impl Entry {
    /// The placeholder of `row`, which an erasure left as ciphertext under
    /// a destroyed key.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError`] for a recording instant out of range.
    pub fn erased(row: &Row) -> Result<Self, ApiError> {
        let time = jiff::Timestamp::from_microsecond(row.recorded_at_micros)
            .map_err(|error| ApiError::store(&error))?;
        Ok(Self::Erased(Placeholder {
            kind: row.event_kind.clone(),
            sequence: row.seq,
            time: time.to_string(),
            erased: true,
        }))
    }
}

impl Api {
    /// Each key of `key_ids` whose EHR `principal` reads, by key id.
    ///
    /// The keys are opened in one statement and each distinct EHR is asked
    /// of the CDR once, under the caller's token, at most
    /// [`reads::PROBES_IN_FLIGHT`] at a time, its answers kept in `answers`,
    /// which the caller keeps for one request; a key of an EHR the caller
    /// does not read, or one an erasure deleted, is left out, as a `404` of
    /// that record would be.
    pub(crate) async fn readable_keys(
        &self,
        principal: &Principal,
        key_ids: impl IntoIterator<Item = Uuid>,
        answers: &reads::ReadAnswers,
    ) -> Result<BTreeMap<Uuid, SubjectKey>, ApiError> {
        let key_ids: Vec<Uuid> = key_ids.into_iter().collect();
        let opened = subject::with_ehrs(self.store.pool(), &key_ids, &self.kek)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let ehrs = opened.iter().map(|(_, ehr)| ehr.clone()).collect();
        let read = reads::CdrReadable {
            cdr: &principal.cdr,
            answers,
            subject: principal.person.subject(),
        }
        .reads(ehrs)
        .await
        .map_err(|error| match error {
            reads::ProbeError::Cdr(error) => ApiError::cdr(&error),
            error => ApiError::store(&error),
        })?;
        Ok(opened
            .into_iter()
            .filter(|(_, ehr)| read.contains(ehr))
            .map(|(key, _)| (key.key_id(), key))
            .collect())
    }

    /// The keys of `key_ids` whose EHR `principal` reads, by key id, and
    /// those an erasure destroyed, whose rows read as placeholders
    /// (`docs/architecture.md` section 8.5).
    pub(crate) async fn history_keys(
        &self,
        principal: &Principal,
        key_ids: Vec<Uuid>,
    ) -> Result<(BTreeMap<Uuid, SubjectKey>, BTreeSet<Uuid>), ApiError> {
        let erased = subject::erased(self.store.pool(), &key_ids)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let held = key_ids
            .into_iter()
            .filter(|key_id| !erased.contains(key_id));
        Ok((
            self.readable_keys(principal, held, &reads::ReadAnswers::default())
                .await?,
            erased,
        ))
    }
}
