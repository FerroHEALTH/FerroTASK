// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `acknowledge_hold` and a hold's expiry through the store (PROC 2.0.0
//! draft, "Task operations", `HOLD` and "Interruption of underway work";
//! `docs/architecture.md` section 7.5).
//!
//! In one transaction the open hold is read, checked through
//! [`ferrotask_engine::moves::hold::acknowledge`] against who answers it,
//! set `acknowledged` under its row version with its `hold_acknowledged`
//! event, and its outcome applied to the held task with that task's
//! `TASK_TRANSITION_EVENT`, the person as actor; the engine's step after
//! the move runs in the same transaction. [`expire_in`] ends a due hold
//! the same way in the scheduler's transaction, the timer as the source.
//! No specification governs the store: our own design.

use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::history::{
    self, Attribution, Header, ItemExecution as HistoryItem, Move as HistoryMove, Pending,
};
use ferrotask_engine::lifecycle::{Item, Task};
use ferrotask_engine::moves::hold::{self, Answerer, HoldRefusal};
use ferrotask_engine::moves::{Move, Stamp};
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use sqlx::{PgConnection, PgPool};

use crate::execution::{self, Change, ExecutionError, Stored, Write};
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
    let stored = store_moves::hold(&mut tx, acknowledging.hold)
        .await
        .map_err(AcknowledgeError::Hold)?
        .ok_or(AcknowledgeError::NotFound)?;
    let attribution = Attribution::new(EventSource::Performer, Some(acknowledging.actor.clone()))
        .map_err(ExecutorError::from)?;
    let head = end(
        &mut Unit::new(&mut tx),
        cdr,
        &stored,
        Ending {
            attribution,
            now: acknowledging.now,
            recording,
        },
        |task, facts| {
            let answerer = if task.owner.as_deref() == Some(acknowledging.actor) {
                Answerer::Owner
            } else if acknowledging.may_reassign {
                Answerer::Reassigner
            } else {
                Answerer::Other
            };
            let mut ended = hold::acknowledge(
                &stored.record,
                answerer,
                acknowledging.actor.clone(),
                facts,
                &task.state,
                Stamp {
                    sequence: 0,
                    now: acknowledging.now,
                },
            )?;
            ended.event.comment = acknowledging.comment.map(str::to_owned);
            Ok(ended)
        },
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| AcknowledgeError::from(ExecutorError::Store(error)))?;
    Ok(head)
}

/// Ends the due hold `stored` by expiry at `now` in `tx`.
///
/// `tx` read the hold under its lock (`moves::due_holds`). The hold's
/// outcome is applied to the held task as the timer's engine move, and the
/// history head it made is returned.
///
/// # Errors
///
/// Returns [`AcknowledgeError::Refused`] for a hold that is not open or not
/// yet due, [`AcknowledgeError::Conflict`] when the hold or its task
/// changed first, and another [`AcknowledgeError`] when a read or write
/// fails; the caller rolls `tx` back.
pub async fn expire_in<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    stored: &Stored<Hold>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Head, AcknowledgeError> {
    end(
        &mut Unit::new(tx),
        cdr,
        stored,
        Ending {
            attribution: Attribution::timer(),
            now,
            recording,
        },
        |task, facts| {
            hold::expire(
                &stored.record,
                facts,
                &task.state,
                Stamp { sequence: 0, now },
            )
        },
    )
    .await
}

/// How a hold's end applies its outcome: who the task's move is
/// attributed to, when, and how it is recorded.
struct Ending<'a> {
    attribution: Attribution,
    now: &'a ZonedDateTime,
    recording: Recording<'a>,
}

/// Ends `stored` as `decide` ends it, given the held task and its facts,
/// and applies the outcome to the task with the engine's step after the
/// move, in `tx`.
async fn end<C, F>(
    tx: &mut Unit<'_>,
    cdr: &C,
    stored: &Stored<Hold>,
    ending: Ending<'_>,
    decide: F,
) -> Result<Head, AcknowledgeError>
where
    C: CdrPort + Sync,
    F: FnOnce(&TaskExecution, Task) -> Result<hold::Ended, HoldRefusal>,
{
    let task_id = execution::uuid(&stored.record.task_execution)?;
    let item = execution::item(tx, task_id, ending.recording.subject).await?;
    let ItemExecution::TaskExecution(task) = item.record else {
        return Err(ExecutorError::NotATask.into());
    };
    let state = tx
        .state(item.execution_id, ending.recording.subject)
        .await?;
    let facts = state.facts(&task)?;
    let ended = decide(&task, facts).map_err(AcknowledgeError::Refused)?;
    match store_moves::end_hold(
        tx,
        &ended.hold,
        stored.row_version,
        ending.recording,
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
    let (moved, event) = outcome(*task, facts, &applied, &ending)?;
    let record = ItemExecution::from(moved.clone());
    match tx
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
            ending.recording,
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
        tx,
        cdr,
        &Moved {
            execution_id: item.execution_id,
            task: &moved,
            now: ending.now,
        },
        ending.recording,
    )
    .await?;
    Ok(crate::history::last(tx, item.execution_id)
        .await
        .map_err(ExecutionError::from)?
        .ok_or(ExecutionError::Inconsistent)?)
}

/// The held task `task` as the hold's outcome `applied` moves it, with its
/// `TASK_TRANSITION_EVENT` under the ending's attribution.
fn outcome(
    task: TaskExecution,
    facts: Task,
    applied: &Move,
    ending: &Ending<'_>,
) -> Result<(TaskExecution, Pending), ExecutorError> {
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
        Header::new(ending.now, ending.attribution.clone()),
        Vec::new(),
        None,
    )?;
    let mut moved = task;
    moved.state = to;
    moved.end_time = Some(Box::new(header_time(ending.now)));
    Ok((moved, event))
}

/// The instant `now` as a record's time.
fn header_time(
    now: &ZonedDateTime,
) -> openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime {
    Header::new(now, Attribution::system()).time().clone()
}
