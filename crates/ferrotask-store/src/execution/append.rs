// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The events of one write, appended to the execution's history and checked
//! against the records the write stores.
//!
//! An event that names a patient is sealed under the operation's subject
//! key, or in a group execution under the key of the patient whose record
//! it records. No specification governs the store: our own design.

use ferrotask_engine::history::Pending;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{ExecutionError, Expected, uuid};
use crate::history::{self, EventTarget, Head};
use crate::transition::Recording;

/// What one event records of the execution records.
enum Records {
    /// The creation of a record, in its first status or state.
    Created(Uuid),
    /// A move of a record from one status or state to another.
    Moved(Uuid, String, String),
    /// A change of a context variable's value.
    Value(String),
    /// None of these.
    Other,
}

fn records(event: &ExecutionEvent) -> Result<Records, ExecutionError> {
    Ok(match event {
        ExecutionEvent::ExecutionStatusEvent(status) => match status.as_ref() {
            ExecutionStatusEvent::ExecutionStatusEvent(data) => match &data.from_status {
                Some(from) => Records::Moved(
                    uuid(&data.target)?,
                    from.as_str().to_owned(),
                    data.to_status.as_str().to_owned(),
                ),
                None => Records::Created(uuid(&data.target)?),
            },
            ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(created) => {
                Records::Created(uuid(&created.target)?)
            }
            ExecutionStatusEvent::TaskPlanExecutionCreatedEvent(created) => {
                Records::Created(uuid(&created.target)?)
            }
        },
        ExecutionEvent::TaskTransitionEvent(transition) => match transition.as_ref() {
            TaskTransitionEvent::TaskTransitionEvent(data) => match &data.from_state {
                Some(from) => Records::Moved(
                    uuid(&data.item_execution)?,
                    from.as_str().to_owned(),
                    data.to_state.as_str().to_owned(),
                ),
                None => Records::Created(uuid(&data.item_execution)?),
            },
            TaskTransitionEvent::ItemExecutionCreatedEvent(created) => {
                Records::Created(uuid(&created.item_execution)?)
            }
        },
        ExecutionEvent::ContextEvent(event) => Records::Value(event.variable.clone()),
        _ => Records::Other,
    })
}

/// Appends `events` to the history of `execution_id` and checks that they
/// record exactly what `expected` holds.
pub(super) async fn append(
    tx: &mut PgConnection,
    execution_id: Uuid,
    recording: Recording<'_>,
    events: Vec<Pending>,
    expected: &mut Expected,
) -> Result<Head, ExecutionError> {
    let mut head = None;
    let mut fresh = Vec::new();
    for pending in events {
        let patient = match records(&pending.clone().at(0))? {
            Records::Created(id) | Records::Moved(id, ..) => expected.patients.get(&id),
            Records::Value(_) | Records::Other => None,
        };
        let target = EventTarget {
            instance_id: execution_id,
            data_category: recording.data_category,
            subject: recording.subject.or(patient),
        };
        let (appended, event) = history::append_event(tx, target, |seq| pending.at(seq)).await?;
        match records(&event)? {
            Records::Created(id) => {
                let found = expected
                    .created
                    .iter()
                    .position(|created| *created == id)
                    .ok_or(ExecutionError::Mismatch)?;
                expected.created.swap_remove(found);
                fresh.push(id);
            }
            // NOTE: PROC 2.0.0 draft, "Group subjects": a record created and moved in one write,
            // such as a task whose focus does not resolve, is stored in the state its last event gives.
            Records::Moved(id, ..) if fresh.contains(&id) => {}
            Records::Moved(id, from, to) => {
                let found = expected
                    .moved
                    .iter()
                    .position(|moved| moved.0 == id && moved.1 == from && moved.2 == to)
                    .ok_or(ExecutionError::Mismatch)?;
                expected.moved.swap_remove(found);
            }
            Records::Value(variable) => expected.values.retain(|value| *value != variable),
            Records::Other => {}
        }
        head = Some(appended);
    }
    let head = head.ok_or(ExecutionError::Unrecorded)?;
    if !expected.created.is_empty() || !expected.moved.is_empty() || !expected.values.is_empty() {
        return Err(ExecutionError::Mismatch);
    }
    Ok(head)
}
