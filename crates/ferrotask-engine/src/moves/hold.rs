// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `HOLD` of the PROC 2.0.0 draft (`HOLD` class, "Interruption of
//! underway work", and the operation `acknowledge_hold`).
//!
//! The engine ends a person's `underway` or `suspended` task only through
//! a hold. [`open`] opens one for an [`Interruption`], with the outcome verb
//! the draft gives its cause and, for an exit with a `hold`, the instant it
//! ends by itself. It ends one of three ways: [`acknowledge`] when the
//! task's owner or a party with the right to reassign answers it,
//! [`expire`] when `hold_until` passes, both applying the outcome through
//! [`EngineMove::HoldEnded`], and [`release`] when the performer ended the
//! task first, which applies nothing.

use jiff::Timestamp;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::hold_state::HoldState;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::structure_event::StructureEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;

use crate::execution::Caller;
use crate::lifecycle::{self, Cause, EngineMove, Item, Refusal, Task, WorkedBy};
use crate::moves::{Move, Stamp};
use crate::temporal::{self, Duration};

/// What ends the scope a person's started task is in.
#[derive(Debug, Clone, PartialEq)]
pub enum Interruption {
    /// An interrupting exit with this outcome, held for `hold` if given.
    Exit {
        /// The exit's outcome.
        outcome: ExitOutcome,
        /// The exit's `hold`.
        hold: Option<Duration>,
    },
    /// A parallel join with `any` or `count`, or a parallel repeat with
    /// `join_count`, that completed.
    Join,
    /// A timeout with this outcome.
    Timeout(TimeoutOutcome),
    /// The end of the execution by an operation its caller called.
    ExecutionEnd {
        /// The operation.
        end: ExecutionEnd,
        /// Who called it, the `source` and `actor` of the hold's event.
        by: Caller,
    },
}

/// The operation that ends an execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionEnd {
    /// `replace_execution`.
    Replace,
    /// `cancel_execution`.
    Cancel,
    /// `abandon_execution`.
    Abandon,
}

impl ExecutionEnd {
    /// Returns the outcome verb of the hold an execution's end opens: `cancel`
    /// for a cancellation or a replacement, `abandon` for an abandonment.
    #[must_use]
    pub fn outcome(self) -> TaskTransition {
        match self {
            Self::Replace | Self::Cancel => TaskTransition::Cancel,
            Self::Abandon => TaskTransition::Abandon,
        }
    }
}

/// Who answers a hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answerer {
    /// The held task's owner.
    Owner,
    /// A party with the right to reassign the task.
    Reassigner,
    /// Anyone else.
    Other,
}

/// A hold opened, with its `hold_opened` event.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    /// The open hold.
    pub hold: Hold,
    /// The `STRUCTURE_EVENT` of kind `hold_opened`.
    pub event: StructureEvent,
}

/// A hold ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Ended {
    /// The hold in its end state.
    pub hold: Hold,
    /// Its `STRUCTURE_EVENT`.
    pub event: StructureEvent,
    /// The outcome applied to the task; `None` for a release.
    pub applied: Option<Move>,
}

/// A step on a hold that is refused.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum HoldRefusal {
    /// Only a person's `underway` or `suspended` task is held.
    #[error("only a person's underway or suspended task is held")]
    NotHeld,
    /// The interruption gives no outcome verb: an exit or timeout outcome
    /// outside its set, or a timeout that only notifies.
    #[error("the interruption ends no task")]
    NoOutcome,
    /// The outcome is not `cancel`, `abandon` or `fail` (`Inv_outcome_verb`).
    #[error("{} is not a hold outcome", .0.as_str())]
    NotAnOutcome(TaskTransition),
    /// The state is outside the `HOLD_STATE` set.
    #[error("{0:?} is not a HOLD_STATE")]
    NotAState(String),
    /// The hold is no longer `open`.
    #[error("the hold is {}, not open", .0.as_str())]
    NotOpen(HoldState),
    /// The caller is neither the task's owner nor entitled to reassign it.
    #[error("only the task's owner or a party with the right to reassign answers the hold")]
    NotEntitled,
    /// The hold has no `hold_until`, so it does not expire.
    #[error("the hold has no hold_until")]
    NoExpiry,
    /// `hold_until` has not passed.
    #[error("the hold has not reached its hold_until")]
    NotDue,
    /// A recorded instant is no RFC 3339 instant.
    #[error("{value:?} is no instant")]
    BadInstant {
        /// The recorded value.
        value: String,
        /// The parse failure.
        #[source]
        source: jiff::Error,
    },
    /// The hold's `hold_until` is out of range.
    #[error("the hold's end is out of range")]
    OutOfRange(#[source] temporal::OutOfRange),
    /// The lifecycle table refuses the outcome in the task's state.
    #[error("the outcome is not allowed in the task's state")]
    Lifecycle(#[source] Refusal),
}

/// The records a hold is opened on.
#[derive(Debug, Clone, PartialEq)]
pub struct Subject {
    /// The new hold's identifier.
    pub uid: HierObjectId,
    /// The work plan execution.
    pub work_plan_execution: HierObjectId,
    /// The held task execution.
    pub task_execution: HierObjectId,
}

/// Returns the open `HOLD` on `subject` with its cause, outcome verb,
/// `hold_until` and opening time, as [`open`] and the end of an execution
/// write it.
#[must_use]
pub fn record(
    subject: Subject,
    cause: HoldCause,
    outcome: TaskTransition,
    hold_until: Option<Iso8601DateTime>,
    created_time: Iso8601DateTime,
) -> Hold {
    Hold {
        uid: subject.uid,
        work_plan_execution: subject.work_plan_execution,
        task_execution: subject.task_execution,
        cause,
        outcome,
        hold_until: hold_until.map(Box::new),
        state: HoldState::Open,
        created_time,
        ended_time: None,
    }
}

/// Returns the `HOLD_CAUSE` and outcome verb of `interruption`
/// ("Interruption of underway work").
///
/// # Errors
///
/// Returns [`HoldRefusal::NoOutcome`] for an outcome outside its set and a
/// timeout that only notifies.
pub fn outcome(interruption: &Interruption) -> Result<(HoldCause, TaskTransition), HoldRefusal> {
    // NOTE: PROC 2.0.0 draft, EXIT_SPEC: an exit with outcome completed cancels the open work of
    // its scope, as one with outcome cancelled does.
    Ok(match interruption {
        Interruption::Exit {
            outcome: ExitOutcome::Cancelled | ExitOutcome::Completed,
            ..
        } => (HoldCause::Exit, TaskTransition::Cancel),
        Interruption::Exit {
            outcome: ExitOutcome::Abandoned,
            ..
        } => (HoldCause::Exit, TaskTransition::Abandon),
        Interruption::Join => (HoldCause::Join, TaskTransition::Cancel),
        Interruption::Timeout(TimeoutOutcome::Abandon) => {
            (HoldCause::Timeout, TaskTransition::Abandon)
        }
        Interruption::Timeout(TimeoutOutcome::Fail) => (HoldCause::Timeout, TaskTransition::Fail),
        Interruption::ExecutionEnd { end, .. } => (HoldCause::ExecutionEnd, end.outcome()),
        Interruption::Exit {
            outcome: ExitOutcome::Other(_),
            ..
        }
        | Interruption::Timeout(TimeoutOutcome::Notify | TimeoutOutcome::Other(_)) => {
            return Err(HoldRefusal::NoOutcome);
        }
    })
}

/// Opens a hold on the task `task` in `state` for `interruption`.
///
/// # Errors
///
/// Returns [`HoldRefusal::NotHeld`] for a task a system works or one that
/// is not `underway` or `suspended`, [`HoldRefusal::NoOutcome`] as
/// [`outcome`] does, and [`HoldRefusal::OutOfRange`] when `hold_until`
/// leaves the range of a date-time.
pub fn open(
    subject: Subject,
    task: Task,
    state: &TaskState,
    interruption: &Interruption,
    stamp: Stamp<'_>,
) -> Result<Opened, HoldRefusal> {
    let started = matches!(state, TaskState::Underway | TaskState::Suspended);
    if !started || task.worked_by != WorkedBy::Person {
        return Err(HoldRefusal::NotHeld);
    }
    let (cause, verb) = outcome(interruption)?;
    // NOTE: PROC 2.0.0 draft, "Interruption of underway work": hold_until is the exit's hold added
    // to the time the hold opened, and is absent for the other causes.
    let hold_until = match interruption {
        Interruption::Exit {
            hold: Some(hold), ..
        } => Some(Box::new(Iso8601DateTime {
            value: temporal::plus(stamp.now, hold)
                .map_err(HoldRefusal::OutOfRange)?
                .timestamp()
                .to_string(),
        })),
        _ => None,
    };
    // NOTE: PROC 2.0.0 draft, history rule "Attribution": an event a person caused names the
    // person, so an execution end's hold carries its caller; the engine's own ends name none.
    let (source, actor) = match interruption {
        Interruption::ExecutionEnd { by, .. } => (by.source.event_source(), Some(by.actor.clone())),
        Interruption::Timeout(_) => (EventSource::Timer, None),
        Interruption::Exit { .. } | Interruption::Join => (EventSource::System, None),
    };
    let hold = record(
        subject,
        cause,
        verb,
        hold_until.map(|until| *until),
        stamp.time(),
    );
    let event = event(&hold, StructureEventKind::HoldOpened, source, actor, stamp);
    Ok(Opened { hold, event })
}

/// Ends `hold` on `answerer`'s `acknowledge_hold` by `actor`, applying its
/// outcome to the task `task` in `state`.
///
/// # Errors
///
/// Returns [`HoldRefusal::NotOpen`] for a hold that is no longer open,
/// [`HoldRefusal::NotEntitled`] for a caller who is neither the owner nor
/// entitled to reassign, and the refusal of the outcome's move.
pub fn acknowledge(
    hold: &Hold,
    answerer: Answerer,
    actor: PartyProxy,
    task: Task,
    state: &TaskState,
    stamp: Stamp<'_>,
) -> Result<Ended, HoldRefusal> {
    is_open(hold)?;
    if answerer == Answerer::Other {
        return Err(HoldRefusal::NotEntitled);
    }
    let applied = apply(hold, task, state)?;
    let ended = end(hold, HoldState::Acknowledged, stamp);
    let event = event(
        &ended,
        StructureEventKind::HoldAcknowledged,
        EventSource::Performer,
        Some(actor),
        stamp,
    );
    Ok(Ended {
        hold: ended,
        event,
        applied: Some(applied),
    })
}

/// Ends `hold` when its `hold_until` has passed, applying its outcome to
/// the task `task` in `state`.
///
/// # Errors
///
/// Returns [`HoldRefusal::NotOpen`] for a hold that is no longer open,
/// [`HoldRefusal::NoExpiry`] for a hold with no `hold_until`,
/// [`HoldRefusal::NotDue`] before it, [`HoldRefusal::BadInstant`] for a
/// `hold_until` that is no instant, and the refusal of the outcome's move.
pub fn expire(
    hold: &Hold,
    task: Task,
    state: &TaskState,
    stamp: Stamp<'_>,
) -> Result<Ended, HoldRefusal> {
    is_open(hold)?;
    let until = hold.hold_until.as_deref().ok_or(HoldRefusal::NoExpiry)?;
    let due: Timestamp = until
        .value
        .parse()
        .map_err(|source| HoldRefusal::BadInstant {
            value: until.value.clone(),
            source,
        })?;
    if stamp.now.timestamp() < due {
        return Err(HoldRefusal::NotDue);
    }
    let applied = apply(hold, task, state)?;
    let ended = end(hold, HoldState::Expired, stamp);
    let event = event(
        &ended,
        StructureEventKind::HoldExpired,
        EventSource::Timer,
        None,
        stamp,
    );
    Ok(Ended {
        hold: ended,
        event,
        applied: Some(applied),
    })
}

/// Ends `hold` because the performer ended its task first; its outcome is
/// not applied.
///
/// # Errors
///
/// Returns [`HoldRefusal::NotOpen`] for a hold that is no longer open.
pub fn release(hold: &Hold, stamp: Stamp<'_>) -> Result<Ended, HoldRefusal> {
    is_open(hold)?;
    let ended = end(hold, HoldState::Released, stamp);
    let event = event(
        &ended,
        StructureEventKind::HoldReleased,
        EventSource::System,
        None,
        stamp,
    );
    Ok(Ended {
        hold: ended,
        event,
        applied: None,
    })
}

fn is_open(hold: &Hold) -> Result<(), HoldRefusal> {
    match &hold.state {
        HoldState::Open => Ok(()),
        HoldState::Other(state) => Err(HoldRefusal::NotAState(state.clone())),
        state => Err(HoldRefusal::NotOpen(state.clone())),
    }
}

fn apply(hold: &Hold, task: Task, state: &TaskState) -> Result<Move, HoldRefusal> {
    let verb = hold.outcome.clone();
    if !matches!(
        verb,
        TaskTransition::Cancel | TaskTransition::Abandon | TaskTransition::Fail
    ) {
        return Err(HoldRefusal::NotAnOutcome(verb));
    }
    let cause = Cause::Engine(EngineMove::HoldEnded(verb.clone()));
    let to = lifecycle::transition(Item::Task(task), state, &verb, &cause)
        .map_err(HoldRefusal::Lifecycle)?;
    Ok(Move { verb, to, cause })
}

fn end(hold: &Hold, state: HoldState, stamp: Stamp<'_>) -> Hold {
    Hold {
        state,
        ended_time: Some(Box::new(stamp.time())),
        ..hold.clone()
    }
}

fn event(
    hold: &Hold,
    kind: StructureEventKind,
    source: EventSource,
    actor: Option<PartyProxy>,
    stamp: Stamp<'_>,
) -> StructureEvent {
    StructureEvent {
        sequence: stamp.sequence,
        time: stamp.time(),
        source,
        actor: actor.map(Box::new),
        reason: None,
        comment: None,
        kind,
        item_execution: Some(hold.task_execution.clone()),
        item_id: None,
        record: Some(hold.uid.clone()),
        code: None,
        instant: None,
    }
}
