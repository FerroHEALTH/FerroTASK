// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task operations `set_business_status` and `set_priority` of the
//! PROC 2.0.0 draft ("Task operations").
//!
//! [`set_in`] writes the code on an open task execution under the row
//! version its caller read, with the `RECORD_EVENT` that sets it, inside
//! the caller's transaction. A terminal task is refused. A priority a
//! person sets is pinned, and clearing it ends the pin and evaluates the
//! task's priority expression again (PROC 2.0.0 draft, "Task priority").
//! No specification governs the store: our own design.

use ferrotask_engine::history::{self, Attribution, Header};
use ferrotask_engine::lifecycle;
use jiff::ZonedDateTime;
use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Write};
use crate::history::Head;
use crate::transition::Recording;
use crate::unit::Unit;

/// The change an operation makes to a task execution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Coded<'a> {
    /// `set_business_status`: the code, or none to clear it.
    BusinessStatus(Option<&'a DvCodedText>),
    /// `set_priority`: the code, which pins the priority, or none, which
    /// clears the pin.
    Priority(Option<&'a TerminologyCode>),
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
    Event(#[from] history::EventRefusal),
    /// The record could not be read or written.
    #[error(transparent)]
    Execution(#[from] ExecutionError),
    /// The task's priority expression could not be evaluated again once
    /// its pin was cleared.
    #[error("the task's priority was not evaluated again")]
    Priority(#[source] Box<crate::executor::ExecutorError>),
}

/// One `set_business_status` or `set_priority`.
#[derive(Debug, Clone)]
pub struct Setting<'a> {
    /// The task execution.
    pub task: Uuid,
    /// The row version the caller read.
    pub expected: i64,
    /// The change.
    pub change: Coded<'a>,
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
/// A clear of a pin the task does not hold changes nothing and returns
/// `None` (RFC 7396: a `null` removes a member only when it is present).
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
) -> Result<Option<Head>, CodeError> {
    let stored = execution::item(tx, setting.task, recording.keys()).await?;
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
    if setting.change == Coded::Priority(None) && task.priority_pinned != Some(true) {
        return Ok(None);
    }
    let header = Header::new(
        setting.now,
        Attribution::new(setting.source.clone(), Some(setting.actor.clone()))?,
    );
    let header = match setting.reason {
        Some(reason) => header.with_reason(reason.clone()),
        None => header,
    };
    let mut set = (*task).clone();
    match setting.change {
        Coded::BusinessStatus(code) => {
            set.business_status = code.map(|code| Box::new(code.clone()));
        }
        Coded::Priority(Some(code)) => {
            set.priority = Some(Box::new(code.clone()));
            set.priority_pinned = Some(true);
        }
        Coded::Priority(None) => set.priority_pinned = None,
    }
    let event = history::changed(header, &*task, &set)?;
    let task = set;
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
        vec![event],
        recording,
    )
    .await
    {
        Ok(head) if setting.change == Coded::Priority(None) => {
            // NOTE: PROC 2.0.0 draft, "Task priority": once the pin is cleared, the expression's value applies again.
            crate::timing::priority::evaluate(
                &mut Unit::new(tx),
                stored.execution_id,
                None,
                setting.now,
                recording,
            )
            .await
            .map_err(|error| CodeError::Priority(Box::new(error)))?;
            Ok(Some(head))
        }
        Ok(head) => Ok(Some(head)),
        Err(ExecutionError::Conflict) => Err(CodeError::Conflict {
            expected: setting.expected,
        }),
        Err(error) => Err(error.into()),
    }
}
