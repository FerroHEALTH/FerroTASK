// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A `TIMEOUT_SPEC` that has passed (PROC 2.0.0 draft, `TIMEOUT_SPEC`).
//!
//! With outcome `abandon` or `fail`, each open task of the timed-out item
//! that is `planned` or `available` ends by that verb at once; a person's
//! `underway` or `suspended` task gets a `HOLD` with that outcome and no
//! `hold_until`; a dispatch task that waits for its callback ends at once
//! and its target is sent a cancellation; and a started decision or
//! sub-plan task finishes by its own end. With outcome `notify` the item
//! stays open and the engine notifies. The module is pure and returns the
//! records as they become with their events, which the caller writes in
//! one transaction after the `timer_fired` event.

use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::definition::timeout_spec::TimeoutSpec;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::dispatch_event::DispatchEvent;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;

use crate::execution::{OpenTask, Work};
use crate::exit;
use crate::history::{Attribution, EventRefusal, Header, Pending};
use crate::lifecycle::{Cause, EngineMove};
use crate::moves::Stamp;
use crate::moves::hold::{self, HoldRefusal, Interruption, Subject};

/// A timeout as it passes.
#[derive(Debug, Clone)]
pub struct Timeout<'a> {
    /// The timeout as the definition states it.
    pub spec: &'a TimeoutSpec,
    /// Every open task execution of the timed-out item: for a task, the
    /// task itself; for a group or a plan, each open task within it.
    pub scope: &'a [OpenTask<'a>],
    /// The work plan execution the holds belong to.
    pub work_plan_execution: &'a HierObjectId,
    /// When it passes.
    pub now: &'a ZonedDateTime,
}

/// A timeout the engine refuses to apply.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TimeoutError {
    /// The outcome is outside the `TIMEOUT_OUTCOME` set.
    #[error("{0:?} is not a TIMEOUT_OUTCOME")]
    NotAnOutcome(String),
    /// A task execution given as open is terminal.
    #[error("task execution {} is not open", .0.value())]
    NotOpen(HierObjectId),
    /// A dispatch task that waits for its callback has no correlation id.
    #[error("dispatch task execution {} has no correlation id", .0.value())]
    NoCorrelation(HierObjectId),
    /// The hold of a person's started task is refused.
    #[error("the hold of task execution {} is refused", .task.value())]
    Hold {
        /// The task execution.
        task: HierObjectId,
        /// The refusal.
        #[source]
        refusal: HoldRefusal,
    },
    /// A move or an event the history model refuses.
    #[error(transparent)]
    Event(#[from] EventRefusal),
}

/// Who a timeout with outcome `notify` notifies.
#[derive(Debug, Clone, PartialEq)]
pub enum Notified {
    /// The performers its `notify` names.
    Performers(PerformerSpec),
    /// The owner of each open task, or the performer kind of the item.
    Owners,
}

/// What a timeout did.
#[derive(Debug, Clone, PartialEq)]
pub struct TimedOut {
    /// The task executions it ended.
    pub tasks: Vec<TaskExecution>,
    /// The holds it opened on a person's started tasks.
    pub holds: Vec<Hold>,
    /// The events, in the order they happen.
    pub events: Vec<Pending>,
    /// Who to notify, for outcome `notify`.
    pub notify: Option<Notified>,
}

/// Applies `timeout` to the open tasks of its item.
///
/// `hold_uid` mints the `uid` of each hold it opens.
///
/// # Errors
///
/// Returns a [`TimeoutError`] for an outcome outside its set, a task of the
/// scope that has ended, a callback wait with no correlation id, and a
/// hold or a move the draft refuses.
pub fn apply(
    timeout: &Timeout<'_>,
    hold_uid: &mut dyn FnMut() -> HierObjectId,
) -> Result<TimedOut, TimeoutError> {
    let outcome = &timeout.spec.outcome;
    let verb = match outcome {
        TimeoutOutcome::Abandon => TaskTransition::Abandon,
        TimeoutOutcome::Fail => TaskTransition::Fail,
        TimeoutOutcome::Notify => {
            return Ok(TimedOut {
                tasks: Vec::new(),
                holds: Vec::new(),
                events: Vec::new(),
                notify: Some(
                    timeout
                        .spec
                        .notify
                        .clone()
                        .map_or(Notified::Owners, Notified::Performers),
                ),
            });
        }
        TimeoutOutcome::Other(other) => return Err(TimeoutError::NotAnOutcome(other.clone())),
    };
    let cause = Cause::Engine(EngineMove::Timeout(outcome.clone()));
    let header = Header::new(timeout.now, Attribution::timer());
    let mut done = TimedOut {
        tasks: Vec::new(),
        holds: Vec::new(),
        events: Vec::new(),
        notify: None,
    };
    for open in timeout.scope {
        let task = open.execution;
        if exit::ended(&task.state)? {
            return Err(TimeoutError::NotOpen(task.uid.clone()));
        }
        let started = matches!(task.state, TaskState::Underway | TaskState::Suspended);
        match (started, open.work) {
            (false, _) => {
                let (moved, event) =
                    exit::moved(task, exit::item(open), &verb, &cause, &header, None)?;
                done.events.push(event);
                done.tasks.push(moved);
            }
            (true, Work::Person) => {
                let opened = hold::open(
                    Subject {
                        uid: hold_uid(),
                        work_plan_execution: timeout.work_plan_execution.clone(),
                        task_execution: task.uid.clone(),
                    },
                    exit::task_facts(open),
                    &task.state,
                    &Interruption::Timeout(outcome.clone()),
                    Stamp {
                        sequence: 0,
                        now: timeout.now,
                    },
                )
                .map_err(|refusal| TimeoutError::Hold {
                    task: task.uid.clone(),
                    refusal,
                })?;
                done.events.push(Pending::new(opened.event)?);
                done.holds.push(opened.hold);
            }
            // NOTE: PROC 2.0.0 draft, TIMEOUT_SPEC: a task waiting for a callback is ended at
            // once, and the engine sends its target a cancellation through the dispatch channel.
            (true, Work::Dispatch) => {
                let correlation_id = task
                    .correlation_id
                    .clone()
                    .ok_or_else(|| TimeoutError::NoCorrelation(task.uid.clone()))?;
                let (moved, event) =
                    exit::moved(task, exit::item(open), &verb, &cause, &header, None)?;
                done.events.push(event);
                done.events.push(Pending::new(DispatchEvent {
                    sequence: 0,
                    time: exit::header_time(timeout.now),
                    source: EventSource::System,
                    actor: None,
                    reason: None,
                    comment: None,
                    task_execution: task.uid.clone(),
                    correlation_id,
                    kind: DispatchKind::CancelSent,
                    outcome: None,
                })?);
                done.tasks.push(moved);
            }
            // NOTE: PROC 2.0.0 draft, "Task lifecycle, Transitions": no row lets a timeout end a
            // started decision or sub-plan task, so it finishes by its own end.
            (true, Work::Decision | Work::SubPlan) => {}
        }
    }
    Ok(done)
}
