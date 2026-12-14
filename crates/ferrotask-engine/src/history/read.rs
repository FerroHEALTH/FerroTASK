// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An event as a reader takes it.
//!
//! [`apply`] folds its change into the target's canonical JSON, the one way
//! a record is rebuilt from the history; [`Rebuilt`] applies a history's
//! events in sequence order to rebuild every record it names, of every
//! record class, at any sequence number; and the accessors read the
//! attributes every event class shares.

#![expect(
    clippy::disallowed_types,
    reason = "EXECUTION_EVENT.change is the draft's `Any`, generated as serde_json::Value: this module is the seam where a record becomes a change and a change becomes a record again"
)]

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use std::collections::BTreeMap;

use serde_json::{Map, Value};

/// Applies the `change` and `cleared` of `event` to `record`, the target's
/// canonical JSON so far, empty before its creation (rule 5). An event with
/// no change leaves it as it is.
pub fn apply(record: &mut Map<String, Value>, event: &ExecutionEvent) {
    each!(event, event => {
        if let Some(cleared) = &event.cleared {
            for name in cleared {
                record.remove(name);
            }
        }
        if let Some(change) = event.change.as_deref().and_then(Value::as_object) {
            record.extend(change.iter().map(|(name, value)| (name.clone(), value.clone())));
        }
    });
}

/// The records of one execution as its history rebuilds them.
///
/// Each record the events name is kept by uid as its canonical JSON (the
/// draft's "History model", rule 5). `CONTEXT_VALUE.value` and
/// `WORK_PLAN_EXECUTION.history_head` are in no change, so no rebuilt record
/// holds them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rebuilt {
    records: BTreeMap<String, Map<String, Value>>,
}

impl Rebuilt {
    /// Rebuilds the records `events` name from the events up to and
    /// including the sequence number `up_to`, or all of them, applying them
    /// in sequence order whatever order they come in.
    #[must_use]
    pub fn of<'a>(
        events: impl IntoIterator<Item = &'a ExecutionEvent>,
        up_to: Option<i64>,
    ) -> Self {
        let mut ordered: Vec<&ExecutionEvent> = events
            .into_iter()
            .filter(|event| up_to.is_none_or(|up_to| sequence(event) <= up_to))
            .collect();
        ordered.sort_by_key(|event| sequence(event));
        let mut rebuilt = Self::default();
        for event in ordered {
            rebuilt.apply(event);
        }
        rebuilt
    }

    /// Applies `event`, the next in sequence order, to the record it names.
    pub fn apply(&mut self, event: &ExecutionEvent) {
        if let Some(target) = target(event) {
            apply(
                self.records.entry(target.value().to_owned()).or_default(),
                event,
            );
        }
    }

    /// Returns the record `uid` as rebuilt, if an event names it.
    #[must_use]
    pub fn get(&self, uid: &str) -> Option<&Map<String, Value>> {
        self.records.get(uid)
    }
}

/// Returns the record `event` changes, if any.
#[must_use]
pub fn target(event: &ExecutionEvent) -> Option<&HierObjectId> {
    each!(event, event => event.target.as_ref())
}

/// Returns the attributes `event` sets on its target, with `_type`.
#[must_use]
pub fn change(event: &ExecutionEvent) -> Option<&Map<String, Value>> {
    each!(event, event => event.change.as_deref().and_then(Value::as_object))
}

/// Returns the names of the attributes `event` made absent on its target.
#[must_use]
pub fn cleared(event: &ExecutionEvent) -> &[String] {
    each!(event, event => event.cleared.as_deref().unwrap_or_default())
}

/// Returns the `time` of `event`.
#[must_use]
pub fn time(event: &ExecutionEvent) -> &Iso8601DateTime {
    each!(event, event => &event.time)
}

/// Returns the `sequence` of `event`.
#[must_use]
pub fn sequence(event: &ExecutionEvent) -> i64 {
    each!(event, event => event.sequence)
}

/// Returns the `source` of `event`.
#[must_use]
pub fn source(event: &ExecutionEvent) -> &EventSource {
    each!(event, event => &event.source)
}

/// Returns the class name of `event`.
#[must_use]
pub fn class_of(event: &ExecutionEvent) -> &'static str {
    match event {
        ExecutionEvent::AllocationEvent(_) => "ALLOCATION_EVENT",
        ExecutionEvent::DecisionEvent(_) => "DECISION_EVENT",
        ExecutionEvent::DispatchEvent(_) => "DISPATCH_EVENT",
        ExecutionEvent::OccurrenceEvent(_) => "OCCURRENCE_EVENT",
        ExecutionEvent::RecordEvent(_) => "RECORD_EVENT",
        ExecutionEvent::TaskTransitionEvent(_) => "TASK_TRANSITION_EVENT",
    }
}

/// The class names of the concrete `EXECUTION_EVENT`s.
pub const CLASSES: [&str; 6] = [
    "ALLOCATION_EVENT",
    "DECISION_EVENT",
    "DISPATCH_EVENT",
    "OCCURRENCE_EVENT",
    "RECORD_EVENT",
    "TASK_TRANSITION_EVENT",
];
