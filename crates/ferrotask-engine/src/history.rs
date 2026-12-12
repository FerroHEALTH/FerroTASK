// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The events of the PROC 2.0.0 draft's history model, built from the moves
//! that cause them.
//!
//! Every change of an execution record is one `EXECUTION_EVENT` of the
//! generated `openehr_proc::draft::proc_2_0::history` classes ("History
//! model", rule 5). [`transition`] is the one way a task lifecycle move
//! becomes its `TASK_TRANSITION_EVENT`: it checks the move against
//! [`lifecycle::transition`] and the event's attribution against the move's
//! cause, so no event records a move the table refuses. [`aggregate`] is a
//! group's aggregate state change, and [`Pending::new`] admits any other
//! event once the invariants of its class hold (`Inv_actor_for_people`,
//! `Inv_actor_for_callbacks`, `Inv_no_actor_for_engine`, `Inv_record_kinds`
//! and the cardinalities the class tables name in prose).
//!
//! An event is [`Pending`] until the history gives it its sequence number:
//! the store appends it under the execution's append lock and calls
//! [`Pending::at`] with the row's number (rule 1).

use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::allocation_event::AllocationEvent;
use openehr_proc::draft::proc_2_0::history::allocation_kind::AllocationKind;
use openehr_proc::draft::proc_2_0::history::context_event::ContextEvent;
use openehr_proc::draft::proc_2_0::history::context_event_kind::ContextEventKind;
use openehr_proc::draft::proc_2_0::history::decision_event::DecisionEvent;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::{
    ExecutionStatusEvent, ExecutionStatusEventData,
};
use openehr_proc::draft::proc_2_0::history::structure_event::StructureEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_proc::draft::proc_2_0::history::task_transition_event::{
    TaskTransitionEvent, TaskTransitionEventData,
};
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::lifecycle::{self, Cause, EngineMove, Item, Refusal};

/// Who or what caused an event: its `source`, and the `actor` exactly when
/// the source names one.
#[derive(Debug, Clone, PartialEq)]
pub struct Attribution {
    source: EventSource,
    actor: Option<PartyProxy>,
}

impl Attribution {
    /// Returns the attribution of an event of `source` caused by `actor`.
    ///
    /// # Errors
    ///
    /// Returns [`EventRefusal::Actor`] when the `EXECUTION_EVENT`
    /// invariants refuse the pair: a person, a notification, a callback or
    /// a service names its actor, and the engine's own sources name none.
    pub fn new(source: EventSource, actor: Option<PartyProxy>) -> Result<Self, EventRefusal> {
        // NOTE: PROC 2.0.0 draft, EXECUTION_EVENT invariants Inv_actor_for_people, Inv_actor_for_callbacks and Inv_no_actor_for_engine.
        let names_actor = match &source {
            EventSource::Performer
            | EventSource::Notification
            | EventSource::Callback
            | EventSource::Service => true,
            EventSource::System | EventSource::Timer | EventSource::StateTrigger => false,
            EventSource::Other(source) => return Err(EventRefusal::NotASource(source.clone())),
        };
        if names_actor != actor.is_some() {
            return Err(EventRefusal::Actor {
                event_source: source,
            });
        }
        Ok(Self { source, actor })
    }

    /// Returns the attribution of an event the engine's own rule caused.
    #[must_use]
    pub fn system() -> Self {
        Self {
            source: EventSource::System,
            actor: None,
        }
    }

    /// Returns the attribution of an event a timer caused.
    #[must_use]
    pub fn timer() -> Self {
        Self {
            source: EventSource::Timer,
            actor: None,
        }
    }

    /// Returns the source.
    #[must_use]
    pub fn source(&self) -> &EventSource {
        &self.source
    }
}

/// The fields every event carries beside its sequence number.
#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    time: Iso8601DateTime,
    attribution: Attribution,
    reason: Option<DvCodedText>,
    comment: Option<String>,
}

impl Header {
    /// Returns the header of an event that took effect at `time`, read from
    /// the clock port, caused as `attribution` says.
    #[must_use]
    pub fn new(time: &ZonedDateTime, attribution: Attribution) -> Self {
        Self {
            time: Iso8601DateTime {
                value: time.strftime("%Y-%m-%dT%H:%M:%S%.f%:z").to_string(),
            },
            attribution,
            reason: None,
            comment: None,
        }
    }

    /// Sets the comment a caller wrote, which holds no clinical value and
    /// no person's name (rule 4); the history keeps it as given.
    #[must_use]
    pub fn with_caller_comment(mut self, comment: String) -> Self {
        self.comment = Some(comment);
        self
    }

    /// Returns the instant the event took effect.
    #[must_use]
    pub fn time(&self) -> &Iso8601DateTime {
        &self.time
    }

    /// Sets the coded reason.
    #[must_use]
    pub fn with_reason(mut self, reason: DvCodedText) -> Self {
        self.reason = Some(reason);
        self
    }

    /// Sets the comment, which holds no clinical value and no person's name
    /// (rule 4); the caller writes it from its own fixed text.
    #[must_use]
    pub fn with_comment(mut self, comment: &'static str) -> Self {
        self.comment = Some(comment.to_owned());
        self
    }
}

/// The item execution a transition event names.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemExecution {
    /// The item execution's uid.
    pub uid: HierObjectId,
    /// Its plan item id.
    pub item_id: String,
    /// Its execution number.
    pub execution_number: i32,
}

/// One lifecycle move: the item, the state it leaves, the verb and its
/// cause, as [`lifecycle::transition`] takes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Move<'a> {
    /// The item execution's kind and facts.
    pub item: Item,
    /// The state it leaves.
    pub from: &'a TaskState,
    /// The verb.
    pub verb: &'a TaskTransition,
    /// What causes it.
    pub cause: &'a Cause,
}

/// An event the history has not yet numbered.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending(ExecutionEvent);

impl Pending {
    /// Admits `event` once the invariants of its class hold. Its
    /// `sequence` is replaced by [`Pending::at`].
    ///
    /// # Errors
    ///
    /// Returns the [`EventRefusal`] of the first invariant that fails.
    pub fn new(event: impl Into<ExecutionEvent>) -> Result<Self, EventRefusal> {
        let event = event.into();
        check(&event)?;
        Ok(Self(event))
    }

    /// Returns the event as appended at `sequence`.
    #[must_use]
    pub fn at(self, sequence: i64) -> ExecutionEvent {
        let mut event = self.0;
        *sequence_mut(&mut event) = sequence;
        event
    }

    /// Returns the event as built.
    #[must_use]
    pub fn event(&self) -> &ExecutionEvent {
        &self.0
    }
}

/// An event the history model refuses.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EventRefusal {
    /// The source is outside the `EVENT_SOURCE` set.
    #[error("{0:?} is not an EVENT_SOURCE")]
    NotASource(String),
    /// The actor is present where the source names none, or absent where
    /// it names one.
    #[error("an event of source {} names its actor exactly when the source is a party", .event_source.as_str())]
    Actor {
        /// The source.
        event_source: EventSource,
    },
    /// The lifecycle table refuses the move.
    #[error(transparent)]
    Move(#[from] Refusal),
    /// The source is not one the move's cause can have.
    #[error("a move caused by {cause:?} is not recorded with source {}", .event_source.as_str())]
    Source {
        /// The cause.
        cause: Cause,
        /// The source.
        event_source: EventSource,
    },
    /// A move names a proposal exactly when it confirms one.
    #[error("a move names its proposal exactly when a person confirmed it")]
    Proposal,
    /// A status event leaves a terminal status other than to
    /// `entered_in_error`, or keeps the status it had.
    #[error("no status event from {from:?} to {}", .to.as_str())]
    Status {
        /// The status before.
        from: Option<ExecutionStatus>,
        /// The status after.
        to: ExecutionStatus,
    },
    /// A field the event's kind asks for is absent, or one it forbids is
    /// present.
    #[error("{class} of kind {kind} breaks {rule}")]
    Kind {
        /// The class.
        class: &'static str,
        /// The kind.
        kind: String,
        /// The rule.
        rule: &'static str,
    },
}

/// Records a lifecycle move of a task execution, or a group execution's
/// `mark_in_error`, as its `TASK_TRANSITION_EVENT`, and returns the state
/// it enters with the event.
///
/// The move is checked by [`lifecycle::transition`]; `header` must carry a
/// source the cause can have ([`sources`]), and `proposal` is the
/// `PROPOSAL` exactly when the cause is [`Cause::Confirmed`] (rule E8).
///
/// # Errors
///
/// Returns [`EventRefusal::Move`] for a move the table refuses,
/// [`EventRefusal::Source`] for a source the cause cannot have, and
/// [`EventRefusal::Proposal`] for a proposal that does not match the cause.
pub fn transition(
    execution: &ItemExecution,
    step: &Move<'_>,
    header: Header,
    entries: Vec<LocatableRef>,
    proposal: Option<HierObjectId>,
) -> Result<(TaskState, Pending), EventRefusal> {
    let Move {
        item,
        from,
        verb,
        cause,
    } = *step;
    let to = lifecycle::transition(item, from, verb, cause)?;
    let source = header.attribution.source();
    if !sources(cause).contains(source) {
        return Err(EventRefusal::Source {
            cause: cause.clone(),
            event_source: source.clone(),
        });
    }
    if matches!(cause, Cause::Confirmed(_)) != proposal.is_some() {
        return Err(EventRefusal::Proposal);
    }
    let event = transition_event(
        execution,
        Some(verb.clone()),
        Some(from.clone()),
        to.clone(),
        header,
        entries,
        proposal,
    );
    Ok((to, Pending(event)))
}

/// Records an aggregate state change of a group execution ("Aggregate
/// state"), which the engine's rule makes and which names no verb.
///
/// # Errors
///
/// Returns [`EventRefusal::Source`] for an attribution other than the
/// engine's own rule.
pub fn aggregate(
    execution: &ItemExecution,
    from: &TaskState,
    to: &TaskState,
    header: Header,
) -> Result<Pending, EventRefusal> {
    if *header.attribution.source() != EventSource::System {
        return Err(EventRefusal::Source {
            cause: Cause::Engine(EngineMove::JoinCompleted),
            event_source: header.attribution.source().clone(),
        });
    }
    Ok(Pending(transition_event(
        execution,
        None,
        Some(from.clone()),
        to.clone(),
        header,
        Vec::new(),
        None,
    )))
}

/// Records a status change of the plan or work plan execution `target` as
/// its `EXECUTION_STATUS_EVENT`.
///
/// # Errors
///
/// Returns [`EventRefusal::Status`] for a change the history model refuses
/// and the refusal of its attribution.
pub fn status(
    header: Header,
    target: HierObjectId,
    from: ExecutionStatus,
    to: ExecutionStatus,
) -> Result<Pending, EventRefusal> {
    Pending::new(ExecutionStatusEvent::ExecutionStatusEvent(
        ExecutionStatusEventData {
            sequence: 0,
            time: header.time,
            source: header.attribution.source,
            actor: header.attribution.actor.map(Box::new),
            reason: header.reason.map(Box::new),
            comment: header.comment,
            target,
            from_status: Some(from),
            to_status: to,
            related_execution: None,
        },
    ))
}

/// Records a change of an execution's shape, or a timer, trigger, proposal
/// or hold step, as its `STRUCTURE_EVENT` of `kind`.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of the first invariant of the class that
/// fails, among them `Inv_record_kinds`.
pub fn shape(
    header: Header,
    kind: StructureEventKind,
    item_execution: Option<HierObjectId>,
    item_id: Option<String>,
    record: Option<HierObjectId>,
) -> Result<Pending, EventRefusal> {
    Pending::new(StructureEvent {
        sequence: 0,
        time: header.time,
        source: header.attribution.source,
        actor: header.attribution.actor.map(Box::new),
        reason: header.reason.map(Box::new),
        comment: header.comment,
        kind,
        item_execution,
        item_id,
        record,
        code: None,
        instant: None,
    })
}

/// Records an evaluation of `module` through a `DECISION_CALL` as its
/// `DECISION_EVENT`, with the result's `uid` when the service returned one
/// and the context variables the call set.
#[must_use]
pub fn decision(
    header: Header,
    task_execution: Option<HierObjectId>,
    module: ModuleId,
    result: Option<HierObjectId>,
    bound_variables: Vec<String>,
) -> Pending {
    Pending(ExecutionEvent::DecisionEvent(Box::new(DecisionEvent {
        sequence: 0,
        time: header.time,
        source: header.attribution.source,
        actor: header.attribution.actor.map(Box::new),
        reason: header.reason.map(Box::new),
        comment: header.comment,
        task_execution,
        module,
        result,
        bound_variables: (!bound_variables.is_empty()).then_some(bound_variables),
    })))
}

/// Records a change of the context variable `variable` as its
/// `CONTEXT_EVENT`, which never holds the value.
#[must_use]
pub fn context(header: Header, variable: &str, kind: ContextEventKind) -> Pending {
    Pending(ExecutionEvent::ContextEvent(ContextEvent {
        sequence: 0,
        time: header.time,
        source: header.attribution.source,
        actor: header.attribution.actor.map(Box::new),
        reason: header.reason.map(Box::new),
        comment: header.comment,
        variable: variable.to_owned(),
        kind,
        source_entry: None,
    }))
}

/// Returns the sources an event of a move with `cause` may name.
///
/// A person's own operation is a performer's or, through an authenticated
/// system, a service's; a confirmed proposal is the confirming person's
/// act; a callback is its target's. Of the engine's moves, a timeout is
/// the timer's, an enable or an exit is a timer's, a state trigger's, a
/// notification's or the engine's rule's, and the end of a hold is its
/// expiry (timer) or its owner's acknowledgement (performer).
#[must_use]
pub fn sources(cause: &Cause) -> &'static [EventSource] {
    match cause {
        Cause::Performer => &[EventSource::Performer, EventSource::Service],
        Cause::Confirmed(_) => &[EventSource::Performer],
        Cause::Callback(_) => &[EventSource::Callback],
        Cause::Engine(EngineMove::Timeout(_)) => &[EventSource::Timer],
        Cause::Engine(EngineMove::HoldEnded(_)) => &[EventSource::Timer, EventSource::Performer],
        Cause::Engine(EngineMove::Availability | EngineMove::Exit(_)) => &[
            EventSource::System,
            EventSource::Timer,
            EventSource::StateTrigger,
            EventSource::Notification,
        ],
        Cause::Engine(_) | Cause::Recovered => &[EventSource::System],
    }
}

fn transition_event(
    execution: &ItemExecution,
    transition: Option<TaskTransition>,
    from_state: Option<TaskState>,
    to_state: TaskState,
    header: Header,
    entries: Vec<LocatableRef>,
    proposal: Option<HierObjectId>,
) -> ExecutionEvent {
    ExecutionEvent::from(TaskTransitionEvent::from(TaskTransitionEventData {
        sequence: 0,
        time: header.time,
        source: header.attribution.source,
        actor: header.attribution.actor.map(Box::new),
        reason: header.reason.map(Box::new),
        comment: header.comment,
        item_execution: execution.uid.clone(),
        item_id: execution.item_id.clone(),
        execution_number: execution.execution_number,
        transition,
        from_state,
        to_state,
        entries: (!entries.is_empty()).then_some(entries),
        proposal,
    }))
}

fn sequence_mut(event: &mut ExecutionEvent) -> &mut i64 {
    match event {
        ExecutionEvent::ExecutionStatusEvent(status) => match status.as_mut() {
            ExecutionStatusEvent::ExecutionStatusEvent(data) => &mut data.sequence,
            ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(created) => &mut created.sequence,
            ExecutionStatusEvent::TaskPlanExecutionCreatedEvent(created) => &mut created.sequence,
        },
        ExecutionEvent::TaskTransitionEvent(transition) => match transition.as_mut() {
            TaskTransitionEvent::TaskTransitionEvent(data) => &mut data.sequence,
            TaskTransitionEvent::ItemExecutionCreatedEvent(created) => &mut created.sequence,
        },
        ExecutionEvent::ExecutionUpdatedEvent(event) => &mut event.sequence,
        ExecutionEvent::AllocationEvent(event) => &mut event.sequence,
        ExecutionEvent::DispatchEvent(event) => &mut event.sequence,
        ExecutionEvent::DecisionEvent(event) => &mut event.sequence,
        ExecutionEvent::ContextEvent(event) => &mut event.sequence,
        ExecutionEvent::StructureEvent(event) => &mut event.sequence,
    }
}

/// Checks the invariants of the event's class.
fn check(event: &ExecutionEvent) -> Result<(), EventRefusal> {
    let (source, actor) = attribution(event);
    Attribution::new(source.clone(), actor.cloned())?;
    match event {
        ExecutionEvent::ExecutionStatusEvent(status) => {
            let (from, to) = match status.as_ref() {
                ExecutionStatusEvent::ExecutionStatusEvent(data) => {
                    if data.from_status.is_none() {
                        return Err(kind(
                            "EXECUTION_STATUS_EVENT",
                            "change",
                            "from_status 1..1 after creation",
                        ));
                    }
                    (&data.from_status, &data.to_status)
                }
                ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(created) => {
                    (&created.from_status, &created.to_status)
                }
                ExecutionStatusEvent::TaskPlanExecutionCreatedEvent(created) => {
                    (&created.from_status, &created.to_status)
                }
            };
            status_change(from.as_ref(), to)
        }
        ExecutionEvent::TaskTransitionEvent(transition) => match transition.as_ref() {
            TaskTransitionEvent::ItemExecutionCreatedEvent(created) => {
                if created.from_state.is_some() || created.transition.is_some() {
                    return Err(kind(
                        "ITEM_EXECUTION_CREATED_EVENT",
                        "creation",
                        "from_state and transition absent at creation",
                    ));
                }
                Ok(())
            }
            TaskTransitionEvent::TaskTransitionEvent(data) => {
                if data.from_state.is_none() {
                    return Err(kind(
                        "TASK_TRANSITION_EVENT",
                        "move",
                        "from_state 1..1 after creation",
                    ));
                }
                Ok(())
            }
        },
        ExecutionEvent::ExecutionUpdatedEvent(event) => {
            // NOTE: PROC 2.0.0 draft, EXECUTION_UPDATED_EVENT invariant Inv_changes_something.
            if event.based_on.is_none()
                && event.encounter.is_none()
                && event.timeline_origin.is_none()
            {
                return Err(kind(
                    "EXECUTION_UPDATED_EVENT",
                    "update",
                    "at least one of based_on, encounter and timeline_origin",
                ));
            }
            Ok(())
        }
        ExecutionEvent::AllocationEvent(event) => allocation(event),
        ExecutionEvent::DispatchEvent(event) => {
            let callback = event.kind == DispatchKind::Callback;
            if callback != event.outcome.is_some()
                || callback != (event.source == EventSource::Callback)
            {
                return Err(kind(
                    "DISPATCH_EVENT",
                    event.kind.as_str(),
                    "outcome and source callback exactly for a callback",
                ));
            }
            Ok(())
        }
        ExecutionEvent::DecisionEvent(_) | ExecutionEvent::ContextEvent(_) => Ok(()),
        ExecutionEvent::StructureEvent(event) => structure(
            &event.kind,
            event.record.is_some(),
            event.code.is_some(),
            event.instant.is_some(),
        ),
    }
}

/// Checks the invariants of `ALLOCATION_EVENT`.
fn allocation(event: &AllocationEvent) -> Result<(), EventRefusal> {
    let released = event.kind == AllocationKind::Released;
    if released == event.owner.is_some() {
        return Err(kind(
            "ALLOCATION_EVENT",
            event.kind.as_str(),
            "owner absent exactly when released",
        ));
    }
    // NOTE: PROC 2.0.0 draft, ALLOCATION_EVENT invariant Inv_previous_owner_by_kind.
    let previous_fits = match event.kind {
        AllocationKind::Reassigned => event.previous_owner.is_some(),
        AllocationKind::Claimed | AllocationKind::Assigned => event.previous_owner.is_none(),
        _ => true,
    };
    if !previous_fits {
        return Err(kind(
            "ALLOCATION_EVENT",
            event.kind.as_str(),
            "previous_owner present when reassigned, absent when claimed or assigned",
        ));
    }
    Ok(())
}

fn attribution(event: &ExecutionEvent) -> (&EventSource, Option<&PartyProxy>) {
    match event {
        ExecutionEvent::ExecutionStatusEvent(status) => match status.as_ref() {
            ExecutionStatusEvent::ExecutionStatusEvent(data) => {
                (&data.source, data.actor.as_deref())
            }
            ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(created) => {
                (&created.source, created.actor.as_deref())
            }
            ExecutionStatusEvent::TaskPlanExecutionCreatedEvent(created) => {
                (&created.source, created.actor.as_deref())
            }
        },
        ExecutionEvent::TaskTransitionEvent(transition) => match transition.as_ref() {
            TaskTransitionEvent::TaskTransitionEvent(data) => (&data.source, data.actor.as_deref()),
            TaskTransitionEvent::ItemExecutionCreatedEvent(created) => {
                (&created.source, created.actor.as_deref())
            }
        },
        ExecutionEvent::ExecutionUpdatedEvent(event) => (&event.source, event.actor.as_deref()),
        ExecutionEvent::AllocationEvent(event) => (&event.source, event.actor.as_deref()),
        ExecutionEvent::DispatchEvent(event) => (&event.source, event.actor.as_deref()),
        ExecutionEvent::DecisionEvent(event) => (&event.source, event.actor.as_deref()),
        ExecutionEvent::ContextEvent(event) => (&event.source, event.actor.as_deref()),
        ExecutionEvent::StructureEvent(event) => (&event.source, event.actor.as_deref()),
    }
}

fn kind(class: &'static str, kind: &str, rule: &'static str) -> EventRefusal {
    EventRefusal::Kind {
        class,
        kind: kind.to_owned(),
        rule,
    }
}

fn terminal(status: &ExecutionStatus) -> bool {
    matches!(
        status,
        ExecutionStatus::Completed
            | ExecutionStatus::Cancelled
            | ExecutionStatus::Abandoned
            | ExecutionStatus::Failed
            | ExecutionStatus::EnteredInError
    )
}

/// A status changes, and a terminal one only to `entered_in_error`, which
/// never changes ("Enumerations", `EXECUTION_STATUS`).
fn status_change(from: Option<&ExecutionStatus>, to: &ExecutionStatus) -> Result<(), EventRefusal> {
    let refused = || EventRefusal::Status {
        from: from.cloned(),
        to: to.clone(),
    };
    if let ExecutionStatus::Other(_) = to {
        return Err(refused());
    }
    let Some(from) = from else {
        return Ok(());
    };
    let changes = from != to && !matches!(from, ExecutionStatus::Other(_));
    let leaves_terminal = terminal(from)
        && (*from == ExecutionStatus::EnteredInError || *to != ExecutionStatus::EnteredInError);
    if !changes || leaves_terminal {
        return Err(refused());
    }
    Ok(())
}

/// `STRUCTURE_EVENT.Inv_record_kinds`, with the `code` and `instant` the
/// class table gives to their kinds.
fn structure(
    event_kind: &StructureEventKind,
    record: bool,
    code: bool,
    instant: bool,
) -> Result<(), EventRefusal> {
    use StructureEventKind as K;
    if let K::Other(other) = event_kind {
        return Err(kind("STRUCTURE_EVENT", other, "a STRUCTURE_EVENT_KIND"));
    }
    let wants_record = matches!(
        event_kind,
        K::ProposalMade
            | K::ProposalConfirmed
            | K::ProposalRejected
            | K::ProposalWithdrawn
            | K::HoldOpened
            | K::HoldAcknowledged
            | K::HoldExpired
            | K::HoldReleased
            | K::ExecutionStarted
    );
    // NOTE: PROC 2.0.0 draft, STRUCTURE_EVENT.code (0..1): the new code of a priority or business status, none once cleared.
    let takes_code = matches!(event_kind, K::PrioritySet | K::BusinessStatusSet);
    let wants_instant = matches!(
        event_kind,
        K::EarliestStartSet | K::DueTimeSet | K::SlotSkipped
    );
    // NOTE: PROC 2.0.0 draft, STRUCTURE_EVENT: Inv_record_kinds, and the kinds the code and instant rows name.
    if wants_record != record {
        return Err(kind(
            "STRUCTURE_EVENT",
            event_kind.as_str(),
            "Inv_record_kinds",
        ));
    }
    if (code && !takes_code) || wants_instant != instant {
        return Err(kind(
            "STRUCTURE_EVENT",
            event_kind.as_str(),
            "code and instant only for their kinds",
        ));
    }
    Ok(())
}
