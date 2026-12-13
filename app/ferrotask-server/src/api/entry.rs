// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One entry of an execution's history as `read_history` answers with it.
//!
//! It is the event, or the placeholder of one sealed under an erased
//! subject's key (`docs/architecture.md` section 8.5). No specification
//! governs the placeholder: our own design.

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_store::history::Row;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::subject;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde::Serialize;
use uuid::Uuid;

use crate::api::error::ApiError;
use crate::api::{Api, Principal};

/// An event the caller may see, or the placeholder of an erased one.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Entry {
    /// An event the caller may see.
    Event(ExecutionEvent),
    /// An event whose subject was erased: its sequence, class and time.
    Erased(Placeholder),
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
    pub(crate) async fn readable_keys(
        &self,
        principal: &Principal,
        key_ids: impl IntoIterator<Item = Uuid>,
    ) -> Result<BTreeMap<Uuid, SubjectKey>, ApiError> {
        let mut keys = BTreeMap::new();
        for key_id in key_ids {
            match self.readable_key(principal, key_id).await {
                Ok(key) => {
                    keys.insert(key_id, key);
                }
                Err(error) if error.status() == http::StatusCode::NOT_FOUND => {}
                Err(error) => return Err(error),
            }
        }
        Ok(keys)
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
        Ok((self.readable_keys(principal, held).await?, erased))
    }
}
