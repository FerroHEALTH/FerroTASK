// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A dispatch task's record as a dispatch or a callback leaves it, with
//! every event the history appends for it (PROC 2.0.0 draft,
//! `TASK_EXECUTION`, `CALLBACK_NOTIFICATION` and "History model").
//!
//! [`sent`] records what [`super::exchange::send`] did: the task's move by
//! the dispatch, its correlation id and the `DISPATCH_EVENT`s.
//! [`called_back`] records what [`super::exchange::callback`] accepted: the
//! callback's `DISPATCH_EVENT`, attributed to its sender, the move its
//! outcome makes, and the entries it reports.

use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::execution::callback_notification::CallbackNotification;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;

use super::exchange::{Callback, Dispatched, item};
use super::{CorrelationId, Dispatchable};
use crate::history::{self, Attribution, EventRefusal, Header, Move, Pending};
use crate::lifecycle::{self, Cause, EngineMove};

/// A task execution as one dispatch step left it, with the events to
/// append in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Recorded {
    /// The task execution.
    pub task: TaskExecution,
    /// The events, the `DISPATCH_EVENT`s before the move they caused.
    pub events: Vec<Pending>,
}

/// Records the dispatch `dispatched` of `task`, resolved as `dispatchable`,
/// under `correlation_id` at `now`.
///
/// The move is the person's whose request made the dispatch, naming the
/// proposal it confirms, else the engine's. The task enters the state the dispatch moved it to and keeps
/// the correlation id; a commenced task takes its `start_time`, an ended one
/// its `end_time`, and a hand-off the execution it started.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of a move or an event the history model
/// refuses.
pub fn sent<E>(
    task: &TaskExecution,
    dispatchable: &Dispatchable,
    dispatched: &Dispatched<E>,
    correlation_id: &CorrelationId,
    now: &ZonedDateTime,
) -> Result<Recorded, EventRefusal> {
    let engine = match dispatched.verb {
        TaskTransition::Commence => EngineMove::BlockingDispatch,
        TaskTransition::Complete => EngineMove::NonBlockingDispatch,
        _ => EngineMove::NotMade,
    };
    let (cause, attribution) = match (&dispatched.by, &dispatched.proposal) {
        (Some(caller), proposal) => (
            proposal
                .as_ref()
                .map_or(Cause::Performer, |_| Cause::Confirmed(engine)),
            Attribution::new(caller.source.event_source(), Some(caller.actor.clone()))?,
        ),
        (None, _) => (Cause::Engine(engine), Attribution::system()),
    };
    let header = Header::new(now, attribution);
    let time = header.time().clone();
    let mut numbered = task.clone();
    numbered.correlation_id = Some(correlation_id.as_str().to_owned());
    // NOTE: PROC 2.0.0 draft, DISPATCH_TASK: the engine clears dispatch_refusal when it sends.
    numbered.dispatch_refusal = None;
    let mut events = Vec::new();
    let mut before = task;
    for record in &dispatched.records {
        // NOTE: PROC 2.0.0 draft, DISPATCH_EVENT: its change holds what it set on the task, here the correlation_id.
        let delta = history::delta::Delta::of(Some(before), &numbered)?;
        before = &numbered;
        events.push(history::event(header.clone(), record.verb(), delta)?);
    }
    let step = history::transition(
        &Move {
            item: item(dispatchable),
            from: &task.state,
            verb: &dispatched.verb,
            cause: &cause,
        },
        &header,
        dispatched.proposal.clone(),
    )?;
    let mut moved = numbered.clone();
    if dispatched.verb == TaskTransition::Commence {
        moved.start_time = Some(Box::new(time.clone()));
    }
    if lifecycle::outcome(step.to())?.is_terminal() {
        moved.end_time = Some(Box::new(time));
    }
    moved.state = step.to().clone();
    if let Some(started) = dispatched
        .receipt
        .as_ref()
        .and_then(|receipt| receipt.started_execution.clone())
    {
        moved.started_execution = Some(started);
    }
    events.push(step.event(header, &numbered, &moved)?);
    Ok(Recorded {
        task: moved,
        events,
    })
}

/// Records the callback `notification` that [`super::exchange::callback`]
/// accepted as `callback` on `task`, resolved as `dispatchable`, sent by
/// `sender` and applied at `now`.
///
/// The callback's `DISPATCH_EVENT` and the move its outcome makes name
/// `sender` as their actor (`EXECUTION_EVENT.Inv_actor_for_callbacks`),
/// and the move carries the callback's `reason`. The reported entries join
/// `reported_entries`, each once, and a `business_status` the callback
/// carries becomes the task's.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of a move or an event the history model
/// refuses.
pub fn called_back(
    task: &TaskExecution,
    dispatchable: &Dispatchable,
    callback: &Callback,
    notification: &CallbackNotification,
    sender: &PartyProxy,
    now: &ZonedDateTime,
) -> Result<Recorded, EventRefusal> {
    let attribution = Attribution::new(EventSource::Callback, Some(sender.clone()))?;
    let mut header = Header::new(now, attribution);
    let time = header.time().clone();
    let mut reported = task.clone();
    if !callback.reported_entries.is_empty() {
        let entries = reported.reported_entries.get_or_insert_with(Vec::new);
        for entry in &callback.reported_entries {
            if !entries.contains(entry) {
                entries.push(entry.clone());
            }
        }
    }
    if let Some(status) = &notification.business_status {
        reported.business_status = Some(status.clone());
    }
    let mut events = vec![history::event(
        header.clone(),
        callback.record.verb(),
        history::delta::Delta::of(Some(task), &reported)?,
    )?];
    let mut moved = reported.clone();
    if let Some((verb, _)) = &callback.moved {
        if let Some(reason) = &notification.reason {
            header = header.with_reason((**reason).clone());
        }
        let step = history::transition(
            &Move {
                item: item(dispatchable),
                from: &task.state,
                verb,
                cause: &Cause::Callback(notification.outcome.clone()),
            },
            &header,
            None,
        )?;
        if lifecycle::outcome(step.to())?.is_terminal() {
            moved.end_time = Some(Box::new(time));
        }
        moved.state = step.to().clone();
        events.push(step.event(header, &reported, &moved)?);
    }
    Ok(Recorded {
        task: moved,
        events,
    })
}
