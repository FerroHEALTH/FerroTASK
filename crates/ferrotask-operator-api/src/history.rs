// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the operator API answers about a work plan execution's history
//! (`docs/architecture.md` section 12).
//!
//! Each event carries its sequence, its class, its verb, its time, the
//! record it moved, the state or status it moved that record to, and the
//! kind of input that caused it (PROC 2.0.0 draft, "History model"). The
//! actor, the reason, the comment, the change itself and every other
//! payload have no member here, so no event names the person who caused it
//! or a value it set.

use serde::{Deserialize, Serialize};

/// One page of an execution's events, in sequence order.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryPage {
    /// The events of the page.
    pub events: Vec<HistoryEvent>,
}

/// The class of an `EXECUTION_EVENT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[expect(
    clippy::enum_variant_names,
    reason = "the variants are the PROC 2.0.0 draft's class names"
)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EventClass {
    /// A `RECORD_EVENT`.
    RecordEvent,
    /// A `TASK_TRANSITION_EVENT`.
    TaskTransitionEvent,
    /// An `ALLOCATION_EVENT`.
    AllocationEvent,
    /// A `DISPATCH_EVENT`.
    DispatchEvent,
    /// A `DECISION_EVENT`.
    DecisionEvent,
    /// An `OCCURRENCE_EVENT`.
    OccurrenceEvent,
}

/// One event of an execution's history.
///
/// An event of a subject whose key an erasure destroyed keeps only its
/// sequence and class, with `erased` set.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryEvent {
    /// The event's `sequence`.
    pub sequence: i64,
    /// Its class.
    pub class: EventClass,
    /// Its verb: a transition, or an allocation, dispatch or occurrence
    /// kind; absent for a record or decision event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verb: Option<String>,
    /// When it took effect in the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    /// The uid of the record it created or changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The `state` or `status` it moved the record to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// The kind of input that caused it, its `EVENT_SOURCE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Whether the event is sealed under an erased subject's key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub erased: bool,
}
