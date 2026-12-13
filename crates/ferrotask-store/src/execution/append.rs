// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The events of one write, appended to the execution's history and checked
//! against the records the write stores.
//!
//! Each event's `change` and `cleared` are folded per target with
//! [`history::apply`], the fold a reader rebuilds records with, and the
//! fold has to agree with the record as stored: a new record equals its
//! fold, and a changed one holds every attribute its events set and none
//! they cleared (the draft's rule H1). An event that names a patient is
//! sealed under the operation's subject key, or in a group execution under
//! the key of the patient whose record it records. No specification
//! governs the store: our own design.

#![expect(
    clippy::disallowed_types,
    reason = "a record's canonical JSON, the form EXECUTION_EVENT.change carries, compared at the store's write seam"
)]

use std::collections::BTreeMap;

use ferrotask_engine::history::{self, Pending, SILENT};
use serde_json::{Map, Value};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{ExecutionError, Expected};
use crate::history::{self as store_history, EventTarget, Head};
use crate::transition::Recording;

/// The fold of one target's events: the attributes they set, and those
/// they cleared and did not set again.
type Fold = (Map<String, Value>, Vec<String>);

/// Appends `events` to the history of `execution_id` and checks that they
/// record exactly what `expected` holds.
pub(super) async fn append(
    tx: &mut PgConnection,
    execution_id: Uuid,
    recording: Recording<'_>,
    events: Vec<Pending>,
    expected: &Expected,
) -> Result<Head, ExecutionError> {
    let mut folds: BTreeMap<String, Fold> = BTreeMap::new();
    let mut head = None;
    for pending in events {
        let target = history::target(pending.event()).map(|target| target.value().to_owned());
        if let Some(target) = &target {
            if !expected.records.contains_key(target) {
                return Err(ExecutionError::Mismatch);
            }
            let (fold, cleared) = folds.entry(target.clone()).or_default();
            history::apply(fold, pending.event());
            if let Some(change) = history::change(pending.event()) {
                cleared.retain(|name| !change.contains_key(name));
            }
            cleared.extend(history::cleared(pending.event()).iter().cloned());
        }
        let patient = target
            .as_deref()
            .and_then(|target| target.parse::<Uuid>().ok())
            .and_then(|id| expected.patients.get(&id));
        let into = EventTarget {
            instance_id: execution_id,
            data_category: recording.data_category,
            subject: recording.subject.or(patient),
        };
        let (appended, _) = store_history::append_event(tx, into, |seq| pending.at(seq)).await?;
        head = Some(appended);
    }
    let head = head.ok_or(ExecutionError::Unrecorded)?;
    for (uid, (record, new)) in &expected.records {
        let Some((fold, cleared)) = folds.get(uid) else {
            if *new {
                return Err(ExecutionError::Mismatch);
            }
            continue;
        };
        let agrees = if *new {
            *fold == spoken(record)
        } else {
            fold.iter()
                .all(|(name, value)| record.get(name) == Some(value))
                && cleared.iter().all(|name| !record.contains_key(name))
        };
        if !agrees {
            return Err(ExecutionError::Mismatch);
        }
    }
    Ok(head)
}

/// The record as its events speak of it: without the attributes no change
/// holds.
fn spoken(record: &Map<String, Value>) -> Map<String, Value> {
    let class = record.get("_type").and_then(Value::as_str);
    record
        .iter()
        .filter(|(name, _)| !class.is_some_and(|class| SILENT.contains(&(class, name.as_str()))))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}
