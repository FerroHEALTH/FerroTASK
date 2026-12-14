// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a write expects of the records it changes, which the history
//! check reads. No specification governs the store: our own design.

use super::ExecutionError;
use std::collections::BTreeMap;

use ferrotask_engine::history::{self};
use uuid::Uuid;

use crate::seal::SubjectKey;

/// What the events of a write must record: each record it created, and
/// each status or state it moved, from and to.
#[derive(Default)]
pub(super) struct Expected {
    /// Each record the write stores, by uid: the canonical JSON of one it
    /// changes, none for one it creates.
    #[expect(
        clippy::disallowed_types,
        reason = "a record's canonical JSON, the form EXECUTION_EVENT.change carries, compared at the store's write seam"
    )]
    pub(super) records: BTreeMap<String, Option<serde_json::Map<String, serde_json::Value>>>,
    /// The records whose status or state the write moves: the uid, the
    /// status or state before and after.
    pub(super) moved: Vec<(Uuid, String, String)>,
    /// The key each item of a group execution was sealed under, by uid,
    /// which seals the events that record it.
    pub(super) patients: BTreeMap<Uuid, SubjectKey>,
}

impl Expected {
    /// Notes that the write stores `record`, which it creates when `new`.
    /// A new record is checked for the event that creates it, which the
    /// engine builds from the record itself; a changed one is checked
    /// against its canonical JSON.
    pub(super) fn stores<R: history::delta::Record>(
        &mut self,
        record: &R,
        new: bool,
    ) -> Result<(), ExecutionError> {
        let json = if new {
            None
        } else {
            let serde_json::Value::Object(json) = serde_json::to_value(record)? else {
                return Err(ExecutionError::Inconsistent);
            };
            Some(json)
        };
        self.records.insert(record.uid().value().to_owned(), json);
        Ok(())
    }

    /// Notes that an update of `rows` rows changed `record`, the row `id`
    /// moving from `was` to `now`; no row is a conflict.
    pub(super) fn changes<R: history::delta::Record>(
        &mut self,
        record: &R,
        rows: u64,
        (id, was, now): (Uuid, String, &str),
    ) -> Result<(), ExecutionError> {
        if rows != 1 {
            return Err(ExecutionError::Conflict);
        }
        self.stores(record, false)?;
        if was != now {
            self.moved.push((id, was, now.to_owned()));
        }
        Ok(())
    }
}
