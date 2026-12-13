// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `acknowledge_hold` through the store (PROC 2.0.0 draft, "Task
//! operations", `HOLD` and "Interruption of underway work";
//! `docs/architecture.md` section 7.5).
//!
//! In one transaction the open hold is read, checked through
//! [`ferrotask_engine::moves::hold::acknowledge`] against who answers it,
//! set `acknowledged` under its row version with its `hold_acknowledged`
//! event, and its outcome applied to the held task with that task's
//! `TASK_TRANSITION_EVENT`, the person as actor; the engine's step after
//! the move runs in the same transaction. No specification governs the
//! store: our own design.

use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::history::{
    self, Attribution, Header, ItemExecution as HistoryItem, Move as HistoryMove, Pending,
};
use ferrotask_engine::lifecycle::{Item, Task};
use ferrotask_engine::moves::hold::{self, Answerer, HoldRefusal};
use ferrotask_engine::moves::{Move, Stamp};
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use sqlx::PgPool;

use crate::execution::{self, Change, ExecutionError, Write};
use crate::executor::{ExecutorError, Moved, after_move};
use crate::history::Head;
use crate::moves::{self as store_moves, MoveError};
use crate::transition::Recording;
use crate::unit::Unit;

/// An `acknowledge_hold` that was not applied; nothing is stored.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AcknowledgeError {
    /// No hold has the uid.
    #[error("no such hold")]
    NotFound,
    /// The draft refused the acknowledgement.
    #[error("the hold was not acknowledged")]
    Refused(#[source] HoldRefusal),
    /// The hold or its task changed under the acknowledgement.
    #[error("the hold or its task changed under the acknowledgement")]
    Conflict,
    /// The hold could not be read or written.
    #[error("the hold could not be read or written")]
    Hold(#[source] MoveError),
    /// The task could not be read, moved or recorded.
    #[error("the held task was not moved")]
    Executor(#[source] Box<ExecutorError>),
}

impl From<ExecutorError> for AcknowledgeError {
    fn from(error: ExecutorError) -> Self {
        Self::Executor(Box::new(error))
    }
}

impl From<ExecutionError> for AcknowledgeError {
    fn from(error: ExecutionError) -> Self {
        Self::Executor(Box::new(error.into()))
    }
}

/// One `acknowledge_hold`.
#[derive(Debug, Clone, Copy)]
pub struct Acknowledging<'a> {
    /// The hold's uid.
    pub hold: &'a str,
    /// The person who acknowledges it, the events' actor.
    pub actor: &'a PartyProxy,
    /// Whether the person holds the right to reassign the held task.
    pub may_reassign: bool,
    /// The instant of the act.
    pub now: &'a ZonedDateTime,
    /// The answerer's comment, which the `hold_acknowledged` event carries.
    pub comment: Option<&'a str>,
}

/// Runs `acknowledge_hold` and returns the history head it made.
///
/// The task's owner, or a person with the right to reassign it, answers
/// the hold; its outcome is then applied to the task as an engine move the
/// person's acknowledgement caused (`source` `performer`).
///
/// # Errors
///
/// Returns [`AcknowledgeError::NotFound`] for no such hold,
/// [`AcknowledgeError::Refused`] for a hold that is not open or a person
/// who may not answer it, [`AcknowledgeError::Conflict`] when the hold or
/// its task changes first, and another [`AcknowledgeError`] when a read or
/// write fails.
pub async fn acknowledge<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    acknowledging: Acknowledging<'_>,
    recording: Recording<'_>,
) -> Result<Head, AcknowledgeError> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| AcknowledgeError::from(ExecutorError::Store(error)))?;
    let mut unit = Unit::new(&mut tx);
    let stored = store_moves::hold(&mut unit, acknowledging.hold)
        .await
        .map_err(AcknowledgeError::Hold)?
        .ok_or(AcknowledgeError::NotFound)?;
    let task_id = execution::uuid(&stored.record.task_execution)?;
    let item = execution::item(&mut unit, task_id, recording.subject).await?;
    let ItemExecution::TaskExecution(task) = item.record else {
        return Err(ExecutorError::NotATask.into());
    };
    let state = unit.state(item.execution_id, recording.subject).await?;
    let facts = state.facts(&task)?;
    let answerer = if task.owner.as_deref() == Some(acknowledging.actor) {
        Answerer::Owner
    } else if acknowledging.may_reassign {
        Answerer::Reassigner
    } else {
        Answerer::Other
    };
    let stamp = Stamp {
        sequence: 0,
        now: acknowledging.now,
    };
    let mut ended = hold::acknowledge(
        &stored.record,
        answerer,
        acknowledging.actor.clone(),
        facts,
        &task.state,
        stamp,
    )
    .map_err(AcknowledgeError::Refused)?;
    ended.event.comment = acknowledging.comment.map(str::to_owned);
    match store_moves::end_hold(
        &mut unit,
        &ended.hold,
        stored.row_version,
        recording,
        vec![Pending::new(ExecutionEvent::from(ended.event)).map_err(ExecutorError::from)?],
    )
    .await
    {
        Ok(_) => {}
        Err(MoveError::Conflict { .. }) => return Err(AcknowledgeError::Conflict),
        Err(error) => return Err(AcknowledgeError::Hold(error)),
    }
    let applied = ended
        .applied
        .ok_or(ExecutorError::from(ExecutionError::Inconsistent))?;
    let (moved, event) = outcome(*task, facts, &applied, acknowledging)?;
    let record = ItemExecution::from(moved.clone());
    match unit
        .write(
            item.execution_id,
            &Change {
                items: vec![Write::Changed {
                    record: &record,
                    row_version: item.row_version,
                }],
                ..Change::default()
            },
            vec![event],
            recording,
        )
        .await
    {
        Ok(_) => {}
        Err(ExecutorError::Execution(ExecutionError::Conflict)) => {
            return Err(AcknowledgeError::Conflict);
        }
        Err(error) => return Err(error.into()),
    }
    after_move(
        &mut unit,
        cdr,
        &Moved {
            execution_id: item.execution_id,
            task: &moved,
            now: acknowledging.now,
        },
        recording,
    )
    .await?;
    let head = crate::history::last(&mut unit, item.execution_id)
        .await
        .map_err(ExecutionError::from)?
        .ok_or(ExecutionError::Inconsistent)?;
    tx.commit()
        .await
        .map_err(|error| AcknowledgeError::from(ExecutorError::Store(error)))?;
    Ok(head)
}

/// The held task `task` as the hold's outcome `applied` moves it, with its
/// `TASK_TRANSITION_EVENT` naming the acknowledging person.
fn outcome(
    task: TaskExecution,
    facts: Task,
    applied: &Move,
    acknowledging: Acknowledging<'_>,
) -> Result<(TaskExecution, Pending), ExecutorError> {
    let attribution = Attribution::new(EventSource::Performer, Some(acknowledging.actor.clone()))?;
    let (to, event) = history::transition(
        &HistoryItem {
            uid: task.uid.clone(),
            item_id: task.item_id.clone(),
            execution_number: task.execution_number,
        },
        &HistoryMove {
            item: Item::Task(facts),
            from: &task.state,
            verb: &applied.verb,
            cause: &applied.cause,
        },
        Header::new(acknowledging.now, attribution),
        Vec::new(),
        None,
    )?;
    let mut moved = task;
    moved.state = to;
    moved.end_time = Some(Box::new(header_time(acknowledging.now)));
    Ok((moved, event))
}

/// The instant `now` as a record's time.
fn header_time(
    now: &ZonedDateTime,
) -> openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime {
    Header::new(now, Attribution::system()).time().clone()
}
