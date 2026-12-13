// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The events of one write, appended to the execution's history and checked
//! against the records the write stores.
//!
//! Each event's `change` and `cleared` are folded per target with
//! [`history::read::apply`], the fold a reader rebuilds records with, and the
//! fold has to agree with the record as stored: a new record has an event
//! that creates it, and every record of the write holds each attribute its
//! events set and none they cleared (the draft's rule H1). An event that names a patient is
//! sealed under the operation's subject key, or in a group execution under
//! the key of the patient whose record it records. No specification
//! governs the store: our own design.

use std::collections::BTreeSet;

use ferrotask_engine::history::{self, Pending};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{ExecutionError, Expected};
use crate::history::{self as store_history, EventTarget, Head};
use crate::transition::Recording;

/// Appends `events` to the history of `execution_id` and checks that they
/// record exactly what `expected` holds.
pub(super) async fn append(
    tx: &mut PgConnection,
    execution_id: Uuid,
    recording: Recording<'_>,
    events: Vec<Pending>,
    expected: &Expected,
) -> Result<Head, ExecutionError> {
    agrees(&events, expected)?;
    let mut head = None;
    for pending in events {
        let patient = history::read::target(pending.event())
            .and_then(|target| target.value().parse::<Uuid>().ok())
            .and_then(|id| expected.patients.get(&id));
        let into = EventTarget {
            instance_id: execution_id,
            data_category: recording.data_category,
            subject: recording.subject.or(patient),
        };
        let (appended, _) = store_history::append_event(tx, into, |seq| pending.at(seq)).await?;
        head = Some(appended);
    }
    head.ok_or(ExecutionError::Unrecorded)
}

/// Whether `events` fold, as [`history::read::apply`] folds them, into what
/// `expected` stores: each new record has an event, and each changed record
/// holds the value the last event that names an attribute set, or lacks one
/// it cleared. Read newest first, so nothing is copied.
fn agrees(events: &[Pending], expected: &Expected) -> Result<(), ExecutionError> {
    // NOTE: no specification governs this: our own design; a proposal or hold an event changes is written beside this write, so only the write's own records are checked.
    let mut decided: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut named: BTreeSet<&str> = BTreeSet::new();
    for event in events.iter().rev().map(Pending::event) {
        let Some(target) = history::read::target(event).map(HierObjectId::value) else {
            continue;
        };
        let Some(stored) = expected.records.get(target) else {
            continue;
        };
        named.insert(target);
        let Some(record) = stored else {
            continue;
        };
        for name in history::read::cleared(event) {
            if decided.insert((target, name)) && record.contains_key(name) {
                return Err(ExecutionError::Mismatch);
            }
        }
        for (name, value) in history::read::change(event).into_iter().flatten() {
            if decided.insert((target, name)) && record.get(name) != Some(value) {
                return Err(ExecutionError::Mismatch);
            }
        }
    }
    if expected
        .records
        .iter()
        .any(|(uid, stored)| stored.is_none() && !named.contains(uid.as_str()))
    {
        return Err(ExecutionError::Mismatch);
    }
    Ok(())
}
