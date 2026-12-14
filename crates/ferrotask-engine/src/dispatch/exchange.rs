// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A dispatch, its callbacks and the end of its wait (PROC 2.0.0 draft,
//! `DISPATCH_TASK`, `CALLBACK_NOTIFICATION`, `TIMEOUT_SPEC`, "Task
//! lifecycle, Transitions" and "Interruption of underway work").

use std::collections::{BTreeMap, BTreeSet};

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::execution::callback_notification::CallbackNotification;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;

use super::{Channel, CorrelationId, Dispatchable, Receipt, Record, Request};
use crate::execution::Caller;
use crate::lifecycle::{self, Cause, EngineMove, Item, Refusal, Task, WorkedBy};

/// An open dispatch: one that waits for its outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct Open {
    task_execution: HierObjectId,
}

impl Open {
    /// Returns the task execution that dispatched.
    #[must_use]
    pub fn task_execution(&self) -> &HierObjectId {
        &self.task_execution
    }
}

/// The correlation ids the engine has sent, and the dispatches still open.
#[derive(Debug, Clone, Default)]
pub struct Dispatches {
    sent: BTreeSet<CorrelationId>,
    open: BTreeMap<CorrelationId, Open>,
}

/// A correlation id another dispatch already carried.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the correlation id {0:?} was sent with another dispatch")]
pub struct DispatchesError(pub CorrelationId);

impl Dispatches {
    /// Returns the registry of one dispatch a store holds open: the
    /// dispatch `correlation_id` of the task execution `task_execution`.
    #[must_use]
    pub fn opened(correlation_id: CorrelationId, task_execution: HierObjectId) -> Self {
        Self {
            sent: BTreeSet::from([correlation_id.clone()]),
            open: BTreeMap::from([(correlation_id, Open { task_execution })]),
        }
    }

    /// Returns the open dispatch `correlation_id` names.
    #[must_use]
    pub fn open(&self, correlation_id: &CorrelationId) -> Option<&Open> {
        self.open.get(correlation_id)
    }

    /// Takes a correlation id for a new dispatch.
    fn take(&mut self, correlation_id: &CorrelationId) -> Result<(), DispatchesError> {
        if self.sent.insert(correlation_id.clone()) {
            Ok(())
        } else {
            Err(DispatchesError(correlation_id.clone()))
        }
    }
}

/// A dispatch that was not made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SendError {
    /// The transition table refuses the move the dispatch makes, so
    /// nothing is sent.
    #[error("the dispatch's move is refused")]
    Refused(#[source] Refusal),
    /// The correlation id was sent before.
    #[error(transparent)]
    Reused(#[from] DispatchesError),
}

/// What a dispatch did. Its `Debug` rendering names no person.
pub struct Dispatched<E> {
    /// The verb that moved the task.
    pub verb: TaskTransition,
    /// The state the task entered.
    pub state: TaskState,
    /// The channel's receipt, when the dispatch was made.
    pub receipt: Option<Receipt>,
    /// The channel's failure, when the dispatch could not be made.
    pub failure: Option<E>,
    /// The `DISPATCH_EVENT`s to record.
    pub records: Vec<Record>,
    /// The person whose request made the dispatch; `None` for the engine.
    pub by: Option<Caller>,
    /// The `PROPOSAL` the person confirmed, when the dispatch is one.
    pub proposal: Option<HierObjectId>,
}

impl<E: std::fmt::Debug> std::fmt::Debug for Dispatched<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dispatched")
            .field("verb", &self.verb)
            .field("state", &self.state)
            .field("receipt", &self.receipt)
            .field("failure", &self.failure)
            .field("records", &self.records)
            .field("by_a_person", &self.by.is_some())
            .field("proposal", &self.proposal)
            .finish()
    }
}

/// Dispatches `request` for `dispatchable`, whose task is in `state`, once
/// through `channel`, as the engine or, for `by`, inside that person's
/// request, which confirms the request's `proposal` when it names one.
///
/// A blocking task is commenced and its dispatch opened; a non-blocking
/// one is completed, recording only that the work was sent; a dispatch the
/// channel cannot make fails the task, by the engine's move. The move is
/// checked against the transition table before anything is sent.
///
/// # Errors
///
/// Returns [`SendError::Refused`] when the table refuses the move the
/// dispatch would make, such as completing a non-blocking task that
/// commits to an EHR, and [`SendError::Reused`] for a correlation id sent
/// before. Nothing is sent then.
pub async fn send<C: Channel>(
    channel: &C,
    dispatches: &mut Dispatches,
    dispatchable: &Dispatchable,
    state: &TaskState,
    (request, by): (&Request, Option<&Caller>),
) -> Result<Dispatched<C::Error>, SendError> {
    let item = item(dispatchable);
    let (verb, engine) = if dispatchable.blocking() {
        (TaskTransition::Commence, EngineMove::BlockingDispatch)
    } else {
        (TaskTransition::Complete, EngineMove::NonBlockingDispatch)
    };
    let proposal = by.and(request.proposal.clone());
    let cause = match (by, &proposal) {
        (None, _) => Cause::Engine(engine),
        (Some(_), None) => Cause::Performer,
        (Some(_), Some(_)) => Cause::Confirmed(engine),
    };
    let entered = lifecycle::transition(item, state, &verb, &cause).map_err(SendError::Refused)?;
    dispatches.take(&request.correlation_id)?;
    let record = |kind| Record {
        task_execution: request.task_execution.clone(),
        correlation_id: request.correlation_id.clone(),
        kind,
        outcome: None,
        source: EventSource::System,
    };
    match channel.send(request).await {
        Ok(receipt) => {
            if dispatchable.blocking() {
                dispatches.open.insert(
                    request.correlation_id.clone(),
                    Open {
                        task_execution: request.task_execution.clone(),
                    },
                );
            }
            Ok(Dispatched {
                verb,
                state: entered,
                receipt: Some(receipt),
                failure: None,
                records: vec![record(DispatchKind::Sent)],
                by: by.cloned(),
                proposal,
            })
        }
        Err(failure) => {
            let failed = lifecycle::transition(
                item,
                state,
                &TaskTransition::Fail,
                &Cause::Engine(EngineMove::NotMade),
            )
            .map_err(SendError::Refused)?;
            Ok(Dispatched {
                verb: TaskTransition::Fail,
                state: failed,
                receipt: None,
                failure: Some(failure),
                records: vec![record(DispatchKind::Failed)],
                by: None,
                proposal: None,
            })
        }
    }
}

/// A callback the engine refuses; it is recorded nowhere in an execution.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CallbackError {
    /// No open dispatch has the callback's correlation id: an unknown id,
    /// or a dispatch that has ended.
    #[error("no open dispatch has the callback's correlation id")]
    NoOpenDispatch,
    /// The callback names a dispatch of another task execution than the
    /// one whose state it was applied to.
    #[error("the callback's dispatch belongs to another task execution")]
    OtherTask,
    /// An entry it carries belongs to another EHR
    /// (`TASK_EXECUTION.Inv_entries_per_patient`).
    #[error("an entry the callback carries belongs to another EHR")]
    EntriesOutsideEhr,
    /// The outcome has no transition from the task's state.
    #[error("the callback's outcome has no transition from the task's state")]
    NoTransition(#[source] Refusal),
}

/// What an accepted callback did.
#[derive(Debug, Clone, PartialEq)]
pub struct Callback {
    /// The verb and the state it entered; `None` for `accepted`, and for
    /// `in_progress` on an `underway` task, which change no state.
    pub moved: Option<(TaskTransition, TaskState)>,
    /// The entries to add to the task execution's `reported_entries`.
    pub reported_entries: Vec<LocatableRef>,
    /// The `DISPATCH_EVENT` to record.
    pub record: Record,
}

/// Applies `notification` to the task execution `task_execution` of
/// `dispatchable`, in `state`, when its correlation id names that task's
/// open dispatch.
///
/// `in_ehr` answers whether a reported entry belongs to the EHR the task
/// execution's entries belong to: [`crate::patient::Placement::holds`] of
/// the callback's entries, placed against [`crate::patient::home`]. A move to a terminal state closes the
/// dispatch, so a later callback for it is refused.
///
/// # Errors
///
/// Returns a [`CallbackError`] for a correlation id that names no open
/// dispatch or one of another task execution, an entry of another EHR, and
/// an outcome with no transition from `state`.
pub fn callback(
    dispatches: &mut Dispatches,
    dispatchable: &Dispatchable,
    task_execution: &HierObjectId,
    state: &TaskState,
    notification: &CallbackNotification,
    in_ehr: impl Fn(&LocatableRef) -> bool,
) -> Result<Callback, CallbackError> {
    // NOTE: PROC 2.0.0 draft, CALLBACK_NOTIFICATION: a callback is matched by its correlation id
    // alone, and one that names no open dispatch is refused and recorded nowhere.
    let correlation_id = CorrelationId::new(notification.correlation_id.clone());
    let open = dispatches
        .open(&correlation_id)
        .ok_or(CallbackError::NoOpenDispatch)?;
    if open.task_execution != *task_execution {
        return Err(CallbackError::OtherTask);
    }
    let reported_entries = notification.entries.clone().unwrap_or_default();
    if !reported_entries.iter().all(in_ehr) {
        return Err(CallbackError::EntriesOutsideEhr);
    }
    let moved = lifecycle::callback(item(dispatchable), state, &notification.outcome)
        .map_err(CallbackError::NoTransition)?;
    let ended = moved
        .as_ref()
        .is_some_and(|(_, to)| lifecycle::outcome(to).is_ok_and(lifecycle::Outcome::is_terminal));
    if ended {
        dispatches.open.remove(&correlation_id);
    }
    Ok(Callback {
        moved,
        reported_entries,
        record: Record {
            task_execution: task_execution.clone(),
            correlation_id,
            kind: DispatchKind::Callback,
            outcome: Some(notification.outcome.clone()),
            source: EventSource::Callback,
        },
    })
}

/// A move on an open dispatch the engine refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EndError {
    /// No open dispatch has the correlation id.
    #[error("no open dispatch has the correlation id")]
    NoOpenDispatch,
    /// The transition table refuses the move.
    #[error("the move that ends the dispatch is refused")]
    Refused(#[source] Refusal),
    /// The timeout outcome is outside the `TIMEOUT_OUTCOME` set.
    #[error("{0:?} is not a TIMEOUT_OUTCOME")]
    UnknownOutcome(String),
}

/// What the end of a wait did.
#[derive(Debug)]
pub struct Ended<E> {
    /// The verb and the state it entered; `None` for a timeout with outcome
    /// `notify`, which leaves the task open.
    pub moved: Option<(TaskTransition, TaskState)>,
    /// The channel's failure to deliver the cancellation, when it failed.
    pub cancel_failure: Option<E>,
    /// The `DISPATCH_EVENT`s to record.
    pub records: Vec<Record>,
}

/// The callback timeout of the open dispatch `correlation_id` passed, with
/// `outcome`; its task is in `state`.
///
/// With `abandon` or `fail` the task ends at once by that verb and the
/// engine sends its target a cancellation; with `notify` the task stays
/// open and the dispatch with it.
///
/// # Errors
///
/// Returns [`EndError::NoOpenDispatch`] for a correlation id that names no
/// open dispatch, and [`EndError::Refused`] for a move the table refuses.
pub async fn timed_out<C: Channel>(
    channel: &C,
    dispatches: &mut Dispatches,
    dispatchable: &Dispatchable,
    correlation_id: &CorrelationId,
    state: &TaskState,
    outcome: &TimeoutOutcome,
) -> Result<Ended<C::Error>, EndError> {
    let verb = match outcome {
        TimeoutOutcome::Abandon => TaskTransition::Abandon,
        TimeoutOutcome::Fail => TaskTransition::Fail,
        TimeoutOutcome::Notify => {
            let open = dispatches
                .open(correlation_id)
                .ok_or(EndError::NoOpenDispatch)?;
            let timed = timed(open, correlation_id);
            return Ok(Ended {
                moved: None,
                cancel_failure: None,
                records: vec![timed],
            });
        }
        TimeoutOutcome::Other(value) => return Err(EndError::UnknownOutcome(value.clone())),
    };
    let cause = Cause::Engine(EngineMove::Timeout(outcome.clone()));
    end(
        channel,
        dispatches,
        dispatchable,
        correlation_id,
        state,
        &verb,
        &cause,
        true,
    )
    .await
}

/// Ends the open dispatch `correlation_id` at once by `cancel`, for an
/// exit, a join or the end of the execution, and sends its target a
/// cancellation ("Interruption of underway work").
///
/// # Errors
///
/// Returns [`EndError::NoOpenDispatch`] for a correlation id that names no
/// open dispatch, and [`EndError::Refused`] for a move the table refuses.
pub async fn end_wait<C: Channel>(
    channel: &C,
    dispatches: &mut Dispatches,
    dispatchable: &Dispatchable,
    correlation_id: &CorrelationId,
    state: &TaskState,
) -> Result<Ended<C::Error>, EndError> {
    let cause = Cause::Engine(EngineMove::CallbackWaitEnded);
    end(
        channel,
        dispatches,
        dispatchable,
        correlation_id,
        state,
        &TaskTransition::Cancel,
        &cause,
        false,
    )
    .await
}

/// Moves the task of an open dispatch by `verb`, closes the dispatch and
/// sends the cancellation.
#[expect(
    clippy::too_many_arguments,
    reason = "the two ends of a wait share every step and differ in their verb, cause and record"
)]
async fn end<C: Channel>(
    channel: &C,
    dispatches: &mut Dispatches,
    dispatchable: &Dispatchable,
    correlation_id: &CorrelationId,
    state: &TaskState,
    verb: &TaskTransition,
    cause: &Cause,
    by_timer: bool,
) -> Result<Ended<C::Error>, EndError> {
    let open = dispatches
        .open(correlation_id)
        .ok_or(EndError::NoOpenDispatch)?
        .clone();
    let to =
        lifecycle::transition(item(dispatchable), state, verb, cause).map_err(EndError::Refused)?;
    let mut records = Vec::new();
    if by_timer {
        records.push(timed(&open, correlation_id));
    }
    dispatches.open.remove(correlation_id);
    let mut cancel_failure = None;
    if lifecycle::sends_cancellation(state, cause) {
        let kind = match channel.cancel(correlation_id).await {
            Ok(()) => DispatchKind::CancelSent,
            Err(failure) => {
                cancel_failure = Some(failure);
                DispatchKind::Failed
            }
        };
        records.push(Record {
            task_execution: open.task_execution.clone(),
            correlation_id: correlation_id.clone(),
            kind,
            outcome: None,
            source: EventSource::System,
        });
    }
    Ok(Ended {
        moved: Some((verb.clone(), to)),
        cancel_failure,
        records,
    })
}

/// The `timed_out` record of an open dispatch.
fn timed(open: &Open, correlation_id: &CorrelationId) -> Record {
    Record {
        task_execution: open.task_execution.clone(),
        correlation_id: correlation_id.clone(),
        kind: DispatchKind::TimedOut,
        outcome: None,
        source: EventSource::Timer,
    }
}

/// The task facts the never-list reads: a dispatch task's work is a
/// system's.
pub(crate) fn item(dispatchable: &Dispatchable) -> Item {
    Item::Task(Task {
        worked_by: WorkedBy::System,
        commits: dispatchable.commits(),
    })
}
