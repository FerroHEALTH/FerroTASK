// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! One entry of an execution's history as `read_history` answers with it.
//!
//! It is the event, or the placeholder of one sealed under an erased
//! subject's key (`docs/architecture.md` section 8.5). No specification
//! governs the placeholder: our own design.

use ferrotask_store::history::Row;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde::Serialize;

use crate::api::error::ApiError;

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
