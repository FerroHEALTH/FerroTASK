// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task operations `set_business_status` and `set_priority` of the
//! PROC 2.0.0 draft ("Task operations").
//!
//! [`set_in`] writes the code on an open task execution under the row
//! version its caller read, with the `STRUCTURE_EVENT` of kind
//! `business_status_set` or `priority_set` that names it, inside the
//! caller's transaction. A terminal task is refused. A performer's
//! `set_priority` on a task whose priority an unattended act set is a
//! clinician's reset instead ([`crate::priority::reset`]), which the caller
//! chooses through [`crate::priority::automated`]. No specification
//! governs the store: our own design.

use ferrotask_engine::history::{Attribution, Header, Pending};
use ferrotask_engine::lifecycle;
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::structure_event::StructureEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Write};
use crate::history::Head;
use crate::transition::Recording;

/// The field of a task execution an operation sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// `business_status`, by `set_business_status`.
    BusinessStatus,
    /// `priority`, by `set_priority`.
    Priority,
}

/// A code write that was not made; the caller's transaction then commits
/// nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CodeError {
    /// The item execution is a group.
    #[error("only a task execution takes a business status or a priority")]
    NotATask,
    /// The task's row version is not the one the caller read.
    #[error("the task execution changed since it was read")]
    Conflict {
        /// The row version the caller read.
        expected: i64,
    },
    /// The task is terminal.
    #[error("a task in {} is terminal", .0.as_str())]
    Terminal(TaskState),
    /// A state outside the `TASK_STATE` set.
    #[error("the task's state is outside TASK_STATE")]
    State(#[source] lifecycle::Refusal),
    /// The history model refused the event.
    #[error(transparent)]
    Event(#[from] ferrotask_engine::history::EventRefusal),
    /// The record could not be read or written.
    #[error(transparent)]
    Execution(#[from] ExecutionError),
}

/// One `set_business_status` or `set_priority`.
#[derive(Debug, Clone)]
pub struct Setting<'a> {
    /// The task execution.
    pub task: Uuid,
    /// The row version the caller read.
    pub expected: i64,
    /// The field set.
    pub field: Field,
    /// The code; none clears the field.
    pub code: Option<&'a DvCodedText>,
    /// Who sets it: a person (`performer`) or a system under its own
    /// identity (`service`).
    pub source: EventSource,
    /// The caller, the event's actor.
    pub actor: &'a PartyProxy,
    /// The caller's coded reason.
    pub reason: Option<&'a DvCodedText>,
    /// The instant of the act.
    pub now: &'a ZonedDateTime,
}

/// Sets the field of an open task execution inside `tx` and returns the
/// history head its event made.
///
/// # Errors
///
/// Returns [`CodeError::NotATask`] for a group, [`CodeError::Conflict`]
/// when the row version is not the one the caller read,
/// [`CodeError::Terminal`] for a terminal task, and another [`CodeError`]
/// when the event is refused or a read or write fails.
pub async fn set_in(
    tx: &mut PgConnection,
    setting: Setting<'_>,
    recording: Recording<'_>,
) -> Result<Head, CodeError> {
    let stored = execution::item(tx, setting.task, recording.subject).await?;
    let ItemExecution::TaskExecution(task) = stored.record else {
        return Err(CodeError::NotATask);
    };
    if stored.row_version != setting.expected {
        return Err(CodeError::Conflict {
            expected: setting.expected,
        });
    }
    if lifecycle::outcome(&task.state)
        .map_err(CodeError::State)?
        .is_terminal()
    {
        return Err(CodeError::Terminal(task.state));
    }
    let header = Header::new(
        setting.now,
        Attribution::new(setting.source.clone(), Some(setting.actor.clone()))?,
    );
    let kind = match setting.field {
        Field::BusinessStatus => StructureEventKind::BusinessStatusSet,
        Field::Priority => StructureEventKind::PrioritySet,
    };
    let code = setting.code.map(|code| Box::new(code.clone()));
    let event = StructureEvent {
        sequence: 0,
        time: header.time().clone(),
        source: setting.source,
        actor: Some(Box::new(setting.actor.clone())),
        reason: setting.reason.map(|reason| Box::new(reason.clone())),
        comment: None,
        kind,
        item_execution: Some(task.uid.clone()),
        item_id: Some(task.item_id.clone()),
        record: None,
        code: code.clone(),
        instant: None,
    };
    let mut task = *task;
    match setting.field {
        Field::BusinessStatus => task.business_status = code,
        Field::Priority => task.priority = code,
    }
    let record = ItemExecution::from(task);
    match execution::write(
        tx,
        stored.execution_id,
        &Change {
            items: vec![Write::Changed {
                record: &record,
                row_version: setting.expected,
            }],
            ..Change::default()
        },
        vec![Pending::new(ExecutionEvent::from(event))?],
        recording,
    )
    .await
    {
        Ok(head) => Ok(head),
        Err(ExecutionError::Conflict) => Err(CodeError::Conflict {
            expected: setting.expected,
        }),
        Err(error) => Err(error.into()),
    }
}
