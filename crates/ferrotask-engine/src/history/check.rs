// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The invariants of each `EXECUTION_EVENT` class.
//!
//! They are checked before an event is admitted to the history.

#![expect(
    clippy::disallowed_types,
    reason = "EXECUTION_EVENT.change is the draft's `Any`, generated as serde_json::Value: this module is the seam where a record becomes a change and a change becomes a record again"
)]

use openehr_proc::draft::proc_2_0::history::allocation_kind::AllocationKind;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::occurrence_kind::OccurrenceKind;
use serde_json::Value;

use super::delta::{TYPE, silent};
use super::read::{change, cleared, target};
use super::{Attribution, EventRefusal, refusal};

/// Checks the invariants of the event's class.
pub(super) fn check(event: &ExecutionEvent) -> Result<(), EventRefusal> {
    let (source, actor) = each!(event, event => (&event.source, event.actor.as_deref()));
    Attribution::new(source.clone(), actor.cloned())?;
    let target = target(event);
    let change = change(event);
    let cleared = cleared(event);
    // NOTE: PROC 2.0.0 draft, EXECUTION_EVENT invariants Inv_change_has_target and Inv_change_is_record.
    let changes = change.is_some() || !cleared.is_empty();
    if changes && target.is_none() {
        return Err(refusal("EXECUTION_EVENT", "Inv_change_has_target"));
    }
    let class = change
        .and_then(|change| change.get(TYPE))
        .and_then(Value::as_str);
    if let Some(change) = change
        && class.is_none_or(|class| {
            !RECORDS.contains(&class) || change.keys().any(|name| silent(class, name))
        })
    {
        return Err(refusal("EXECUTION_EVENT", "Inv_change_is_record"));
    }
    match event {
        // NOTE: PROC 2.0.0 draft, RECORD_EVENT invariant Inv_changes_something.
        ExecutionEvent::RecordEvent(_) if !changes => {
            Err(refusal("RECORD_EVENT", "Inv_changes_something"))
        }
        // NOTE: PROC 2.0.0 draft, TASK_TRANSITION_EVENT invariant Inv_target_task, with a group's mark_in_error.
        ExecutionEvent::TaskTransitionEvent(_)
            if !matches!(class, Some("TASK_EXECUTION" | "GROUP_EXECUTION"))
                || !change.is_some_and(|change| change.contains_key("state")) =>
        {
            Err(refusal("TASK_TRANSITION_EVENT", "Inv_target_task"))
        }
        // NOTE: PROC 2.0.0 draft, ALLOCATION_EVENT invariant Inv_owner_by_kind.
        ExecutionEvent::AllocationEvent(allocation)
            if matches!(allocation.kind, AllocationKind::Other(_))
                || (allocation.kind == AllocationKind::Released)
                    != cleared.iter().any(|name| name == "owner") =>
        {
            Err(refusal("ALLOCATION_EVENT", "Inv_owner_by_kind"))
        }
        ExecutionEvent::DispatchEvent(dispatch) => {
            let callback = dispatch.kind == DispatchKind::Callback;
            if callback != dispatch.outcome.is_some()
                || callback != (dispatch.source == EventSource::Callback)
            {
                return Err(refusal(
                    "DISPATCH_EVENT",
                    "outcome and source callback exactly for a callback",
                ));
            }
            Ok(())
        }
        // NOTE: PROC 2.0.0 draft, OCCURRENCE_EVENT invariants Inv_no_change and Inv_notification_kind.
        ExecutionEvent::OccurrenceEvent(occurrence)
            if target.is_some()
                || changes
                || matches!(occurrence.kind, OccurrenceKind::Other(_))
                || (occurrence.kind == OccurrenceKind::Notification)
                    != occurrence.notification.is_some() =>
        {
            Err(refusal("OCCURRENCE_EVENT", "Inv_notification_kind"))
        }
        _ => Ok(()),
    }
}

/// The record classes of rule 5.
pub(super) const RECORDS: [&str; 7] = [
    "WORK_PLAN_EXECUTION",
    "TASK_PLAN_EXECUTION",
    "GROUP_EXECUTION",
    "TASK_EXECUTION",
    "CONTEXT_VALUE",
    "PROPOSAL",
    "HOLD",
];
