// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The events of the PROC 2.0.0 draft's history model, built from the moves
//! that cause them.
//!
//! Every change of an execution record is in one `EXECUTION_EVENT` of the
//! generated `openehr_proc::draft::proc_2_0::history` classes, whose
//! `target` names the record and whose `change` and `cleared` carry what it
//! set and made absent ("History model", rules 5 and 6). [`Delta::of`] is
//! the one way a record change becomes those three attributes, for every
//! record class, by comparing the record's canonical JSON before and after;
//! [`apply`] is its inverse, the one fold a reader rebuilds a record with.
//! A new attribute of a record class therefore needs no change here.
//!
//! [`transition`] checks a task lifecycle move against
//! [`lifecycle::transition`] and the event's attribution against the move's
//! cause before the move is recorded, and [`Pending::new`] admits an event
//! once the invariants of its class hold (`Inv_actor_for_people`,
//! `Inv_actor_for_callbacks`, `Inv_no_actor_for_engine`,
//! `Inv_change_has_target`, `Inv_changes_something`, `Inv_target_task`,
//! `Inv_owner_by_kind` and `Inv_notification_kind`).
//!
//! An event is [`Pending`] until the history gives it its sequence number:
//! the store appends it under the execution's append lock and calls
//! [`Pending::at`] with the row's number (rule 1).

#![expect(
    clippy::disallowed_types,
    reason = "EXECUTION_EVENT.change is the draft's `Any`, generated as serde_json::Value: this module is the seam where a record becomes a change and a change becomes a record again"
)]

use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::allocation_event::AllocationEvent;
use openehr_proc::draft::proc_2_0::history::allocation_kind::AllocationKind;
use openehr_proc::draft::proc_2_0::history::decision_event::DecisionEvent;
use openehr_proc::draft::proc_2_0::history::dispatch_event::DispatchEvent;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::occurrence_event::OccurrenceEvent;
use openehr_proc::draft::proc_2_0::history::occurrence_kind::OccurrenceKind;
use openehr_proc::draft::proc_2_0::history::record_event::RecordEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::{Map, Value};

use crate::lifecycle::{self, Cause, EngineMove, Item, Refusal};

/// Runs `$body` with `$event` bound to the payload of whichever
/// `EXECUTION_EVENT` subtype `$on` holds; every payload carries the
/// attributes the abstract class declares under the same names.
macro_rules! each {
    ($on:expr, $event:ident => $body:expr) => {
        match $on {
            ExecutionEvent::AllocationEvent($event) => $body,
            ExecutionEvent::DecisionEvent($event) => $body,
            ExecutionEvent::DispatchEvent($event) => $body,
            ExecutionEvent::OccurrenceEvent($event) => $body,
            ExecutionEvent::RecordEvent($event) => $body,
            ExecutionEvent::TaskTransitionEvent($event) => $body,
        }
    };
}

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

    /// Returns the attribution of an event a performer or a service caused,
    /// which names its actor.
    pub(crate) fn party(source: crate::execution::Source, actor: PartyProxy) -> Self {
        Self {
            source: source.event_source(),
            actor: Some(actor),
        }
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

/// The attributes every event carries beside its sequence number and its
/// change.
#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    time: Iso8601DateTime,
    attribution: Attribution,
    reason: Option<DvCodedText>,
    comment: Option<String>,
    authorisation: Option<String>,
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
            authorisation: None,
        }
    }

    /// Returns the header of an event that took effect at `time`, as the
    /// history writes it, caused as `attribution` says.
    #[must_use]
    pub fn at(time: Iso8601DateTime, attribution: Attribution) -> Self {
        Self {
            time,
            attribution,
            reason: None,
            comment: None,
            authorisation: None,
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

    /// Returns the attribution.
    #[must_use]
    pub fn attribution(&self) -> &Attribution {
        &self.attribution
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

    /// Names the authorisation of the implementation a move the engine made
    /// without a person ran under (PROC 2.0.0 draft, "Task priority").
    #[must_use]
    pub fn with_authorisation(mut self, authorisation: String) -> Self {
        self.authorisation = Some(authorisation);
        self
    }
}

/// A record class of the history model's rule 5, whose changes events
/// carry.
pub trait Record: serde::Serialize {
    /// Returns the record's uid, which an event's `target` names.
    fn uid(&self) -> &HierObjectId;
}

macro_rules! record {
    ($($class:ty),+) => {
        $(impl Record for $class {
            fn uid(&self) -> &HierObjectId {
                &self.uid
            }
        })+
    };
}

record!(
    WorkPlanExecution,
    TaskPlanExecution,
    GroupExecution,
    TaskExecution,
    ContextValue,
    Proposal,
    Hold
);

impl Record for ItemExecution {
    fn uid(&self) -> &HierObjectId {
        match self {
            Self::GroupExecution(group) => &group.uid,
            Self::TaskExecution(task) => &task.uid,
        }
    }
}

/// The attributes no change holds: `CONTEXT_VALUE.value`, a clinical value
/// (rule 4), and `WORK_PLAN_EXECUTION.history_head`, which is always the
/// segment that holds the newest event.
// NOTE: PROC 2.0.0 draft, "History model", rule 5: the two attributes a change never holds.
pub const SILENT: [(&str, &str); 2] = [
    ("CONTEXT_VALUE", "value"),
    ("WORK_PLAN_EXECUTION", "history_head"),
];

const TYPE: &str = "_type";

/// What an event sets on its target: the attributes it set with their new
/// values, and the names of those it made absent.
#[derive(Debug, Clone, PartialEq)]
pub struct Delta {
    target: HierObjectId,
    change: Map<String, Value>,
    cleared: Vec<String>,
}

impl Delta {
    /// Returns what turns `before` into `after`, or what creates `after`
    /// when `before` is `None`; `None` when nothing changed.
    ///
    /// # Errors
    ///
    /// Returns [`EventRefusal::Record`] when a record does not encode as a
    /// JSON object with its `_type`.
    pub fn of<R: Record>(before: Option<&R>, after: &R) -> Result<Option<Self>, EventRefusal> {
        let mut change = object(after)?;
        let class = class(&change)?.to_owned();
        change.retain(|name, _| !silent(&class, name));
        let mut cleared = Vec::new();
        if let Some(before) = before {
            let before = object(before)?;
            status_change(before.get("status"), change.get("status"))?;
            for (name, value) in before {
                if name == TYPE || silent(&class, &name) {
                    continue;
                }
                match change.get(&name) {
                    None => cleared.push(name),
                    Some(now) if *now == value => {
                        change.remove(&name);
                    }
                    Some(_) => {}
                }
            }
        }
        if change.len() == 1 && cleared.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self {
            target: after.uid().clone(),
            change,
            cleared,
        }))
    }

    /// Returns the record the delta changes.
    #[must_use]
    pub fn target(&self) -> &HierObjectId {
        &self.target
    }

    /// Returns whether the delta sets or clears `attribute`.
    #[must_use]
    pub fn touches(&self, attribute: &str) -> bool {
        self.change.contains_key(attribute) || self.cleared.iter().any(|name| name == attribute)
    }
}

/// A status changes only out of an open one, or from a terminal one to
/// `entered_in_error`, which never changes ("Enumerations",
/// `EXECUTION_STATUS`).
fn status_change(from: Option<&Value>, to: Option<&Value>) -> Result<(), EventRefusal> {
    const TERMINAL: [&str; 5] = [
        "completed",
        "cancelled",
        "abandoned",
        "failed",
        "entered_in_error",
    ];
    let (Some(from), Some(to)) = (from.and_then(Value::as_str), to.and_then(Value::as_str)) else {
        return Ok(());
    };
    // NOTE: PROC 2.0.0 draft, "Enumerations", EXECUTION_STATUS: a terminal status changes only to entered_in_error, which never changes.
    if from != to
        && TERMINAL.contains(&from)
        && (from == "entered_in_error" || to != "entered_in_error")
    {
        return Err(EventRefusal::Status {
            from: from.to_owned(),
            to: to.to_owned(),
        });
    }
    Ok(())
}

fn object<R: serde::Serialize>(record: &R) -> Result<Map<String, Value>, EventRefusal> {
    match serde_json::to_value(record).map_err(|_unencodable| EventRefusal::Record)? {
        Value::Object(map) => Ok(map),
        _ => Err(EventRefusal::Record),
    }
}

fn class(record: &Map<String, Value>) -> Result<&str, EventRefusal> {
    record
        .get(TYPE)
        .and_then(Value::as_str)
        .ok_or(EventRefusal::Record)
}

fn silent(class: &str, attribute: &str) -> bool {
    SILENT.contains(&(class, attribute))
}

/// Applies the `change` and `cleared` of `event` to `record`, the target's
/// canonical JSON so far, empty before its creation (rule 5). An event with
/// no change leaves it as it is.
pub fn apply(record: &mut Map<String, Value>, event: &ExecutionEvent) {
    each!(event, event => {
        if let Some(cleared) = &event.cleared {
            for name in cleared {
                record.remove(name);
            }
        }
        if let Some(change) = event.change.as_deref().and_then(Value::as_object) {
            record.extend(change.iter().map(|(name, value)| (name.clone(), value.clone())));
        }
    });
}

/// Returns the record `event` changes, if any.
#[must_use]
pub fn target(event: &ExecutionEvent) -> Option<&HierObjectId> {
    each!(event, event => event.target.as_ref())
}

/// Returns the attributes `event` sets on its target, with `_type`.
#[must_use]
pub fn change(event: &ExecutionEvent) -> Option<&Map<String, Value>> {
    each!(event, event => event.change.as_deref().and_then(Value::as_object))
}

/// Returns the names of the attributes `event` made absent on its target.
#[must_use]
pub fn cleared(event: &ExecutionEvent) -> &[String] {
    each!(event, event => event.cleared.as_deref().unwrap_or_default())
}

/// Returns the `time` of `event`.
#[must_use]
pub fn time(event: &ExecutionEvent) -> &Iso8601DateTime {
    each!(event, event => &event.time)
}

/// Returns the `sequence` of `event`.
#[must_use]
pub fn sequence(event: &ExecutionEvent) -> i64 {
    each!(event, event => event.sequence)
}

/// Returns the `source` of `event`.
#[must_use]
pub fn source(event: &ExecutionEvent) -> &EventSource {
    each!(event, event => &event.source)
}

/// Returns the class name of `event`.
#[must_use]
pub fn class_of(event: &ExecutionEvent) -> &'static str {
    match event {
        ExecutionEvent::AllocationEvent(_) => "ALLOCATION_EVENT",
        ExecutionEvent::DecisionEvent(_) => "DECISION_EVENT",
        ExecutionEvent::DispatchEvent(_) => "DISPATCH_EVENT",
        ExecutionEvent::OccurrenceEvent(_) => "OCCURRENCE_EVENT",
        ExecutionEvent::RecordEvent(_) => "RECORD_EVENT",
        ExecutionEvent::TaskTransitionEvent(_) => "TASK_TRANSITION_EVENT",
    }
}

/// The class names of the concrete `EXECUTION_EVENT`s.
pub const CLASSES: [&str; 6] = [
    "ALLOCATION_EVENT",
    "DECISION_EVENT",
    "DISPATCH_EVENT",
    "OCCURRENCE_EVENT",
    "RECORD_EVENT",
    "TASK_TRANSITION_EVENT",
];

/// The meaning an event carries beside its change: none for a
/// `RECORD_EVENT`, the verb of each other class with a change.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Verb {
    /// A plain change, creation included.
    Record,
    /// A lifecycle move of a task execution, from [`transition`].
    Transition(Moved),
    /// A change of who owns a task or task plan execution.
    Allocation {
        /// What happened.
        kind: AllocationKind,
        /// The roles the new owner was matched against.
        owner_roles: Vec<DvCodedText>,
    },
    /// A dispatch of a dispatch task, or a callback, timeout or failure.
    Dispatch {
        /// The dispatch's correlation identifier.
        correlation_id: String,
        /// What happened.
        kind: DispatchKind,
        /// For a callback, the outcome it reported.
        outcome: Option<CallbackOutcome>,
    },
    /// An evaluation of a decision module through a `DECISION_CALL`.
    Decision {
        /// The module evaluated.
        module: ModuleId,
        /// The result's uid, absent when the evaluation failed.
        result: Option<HierObjectId>,
        /// The context variables the call set.
        bound_variables: Vec<String>,
    },
}

/// Something that occurred and changed no record by itself
/// (`OCCURRENCE_EVENT`).
#[derive(Debug, Clone, PartialEq)]
pub struct Occurrence {
    /// What occurred.
    pub kind: OccurrenceKind,
    /// The item execution concerned.
    pub item_execution: Option<HierObjectId>,
    /// The plan item, branch or discretionary item id concerned.
    pub item_id: Option<String>,
    /// The instant a timer was due, or a skipped slot or violated bound.
    pub instant: Option<Iso8601DateTime>,
    /// For a notification, its kind.
    pub notification: Option<DvCodedText>,
}

impl Occurrence {
    /// Returns an occurrence of `kind` that names nothing else.
    #[must_use]
    pub fn of(kind: OccurrenceKind) -> Self {
        Self {
            kind,
            item_execution: None,
            item_id: None,
            instant: None,
            notification: None,
        }
    }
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

/// A lifecycle move the table and the attribution admit, with the state it
/// enters.
#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    transition: TaskTransition,
    proposal: Option<HierObjectId>,
    to: TaskState,
}

impl Moved {
    /// Returns the move `transition` into `to` that an engine rule makes
    /// on behalf of an act whose own event names the act's caller, once
    /// the caller has checked it against [`lifecycle::transition`].
    pub(crate) fn checked(transition: TaskTransition, to: TaskState) -> Self {
        Self {
            transition,
            proposal: None,
            to,
        }
    }

    /// Returns the state the move enters.
    #[must_use]
    pub fn to(&self) -> &TaskState {
        &self.to
    }

    /// Returns the `TASK_TRANSITION_EVENT` of the move that turned
    /// `before` into `after`.
    ///
    /// # Errors
    ///
    /// Returns the [`EventRefusal`] of [`Delta::of`] and of
    /// `Inv_target_task`.
    pub fn event<R: Record>(
        self,
        header: Header,
        before: &R,
        after: &R,
    ) -> Result<Pending, EventRefusal> {
        event(
            header,
            Verb::Transition(self),
            Delta::of(Some(before), after)?,
        )
    }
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
        each!(&mut event, event => event.sequence = sequence);
        event
    }

    /// Returns the event as built.
    #[must_use]
    pub fn event(&self) -> &ExecutionEvent {
        &self.0
    }

    /// Sets the attributes `names` of `record`, as it now is, into the
    /// change when the event targets it; an attribute `record` lacks
    /// leaves the change.
    ///
    /// # Errors
    ///
    /// Returns [`EventRefusal::Record`] when the record does not encode.
    pub fn amend<R: Record>(&mut self, record: &R, names: &[&str]) -> Result<(), EventRefusal> {
        if target(&self.0) != Some(record.uid()) {
            return Ok(());
        }
        let mut now = object(record)?;
        each!(&mut self.0, event => {
            if let Some(Value::Object(change)) = event.change.as_deref_mut() {
                for name in names {
                    match now.remove(*name) {
                        Some(value) => change.insert((*name).to_owned(), value),
                        None => change.remove(*name),
                    };
                }
            }
        });
        Ok(())
    }
}

/// Returns the event of `verb` that makes `delta`, once the invariants of
/// its class hold.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of the first invariant that fails.
pub fn event(header: Header, verb: Verb, delta: Option<Delta>) -> Result<Pending, EventRefusal> {
    let Header {
        time,
        attribution: Attribution { source, actor },
        reason,
        comment,
        authorisation,
    } = header;
    let actor = actor.map(Box::new);
    let reason = reason.map(Box::new);
    let (target, change, cleared) = match delta {
        Some(Delta {
            target,
            change,
            cleared,
        }) => (
            Some(target),
            Some(Box::new(Value::Object(change))),
            (!cleared.is_empty()).then_some(cleared),
        ),
        None => (None, None, None),
    };
    // NOTE: every subtype repeats the EXECUTION_EVENT attributes, so one macro fills them.
    macro_rules! with_header {
        ($class:ident { $($field:ident: $value:expr),* $(,)? }) => {
            ExecutionEvent::from($class {
                sequence: 0,
                time,
                source,
                actor,
                reason,
                comment,
                authorisation,
                target,
                change,
                cleared,
                $($field: $value),*
            })
        };
    }
    let event = match verb {
        Verb::Record => with_header!(RecordEvent {}),
        Verb::Transition(moved) => with_header!(TaskTransitionEvent {
            transition: moved.transition,
            proposal: moved.proposal,
        }),
        Verb::Allocation { kind, owner_roles } => with_header!(AllocationEvent {
            kind: kind,
            owner_roles: (!owner_roles.is_empty()).then_some(owner_roles),
        }),
        Verb::Dispatch {
            correlation_id,
            kind,
            outcome,
        } => with_header!(DispatchEvent {
            correlation_id: correlation_id,
            kind: kind,
            outcome: outcome,
        }),
        Verb::Decision {
            module,
            result,
            bound_variables,
        } => with_header!(DecisionEvent {
            module: module,
            result: result,
            bound_variables: (!bound_variables.is_empty()).then_some(bound_variables),
        }),
    };
    Pending::new(event)
}

/// Returns the `RECORD_EVENT` that turns `before` into `after`, or creates
/// `after`; `None` when nothing changed.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of [`Delta::of`].
pub fn record<R: Record>(
    header: Header,
    before: Option<&R>,
    after: &R,
) -> Result<Option<Pending>, EventRefusal> {
    Delta::of(before, after)?
        .map(|delta| event(header, Verb::Record, Some(delta)))
        .transpose()
}

/// Returns the `RECORD_EVENT` that creates `record`, carrying every
/// attribute of it but the silent ones.
///
/// # Panics
///
/// Never: a generated record encodes as a JSON object with its `_type`,
/// and a creation always holds its `_type` and `uid`.
#[must_use]
pub fn created<R: Record>(header: Header, new: &R) -> Pending {
    #[expect(
        clippy::expect_used,
        reason = "a generated record encodes as a JSON object with its _type, and a creation always holds its _type and uid"
    )]
    record(header, None, new)
        .expect("a record should encode as an object of its class")
        .expect("a creation should change something")
}

/// Returns the `RECORD_EVENT` of a move that changes `before` into
/// `after`.
///
/// # Errors
///
/// Returns [`EventRefusal::Unchanged`] when `after` equals `before`, and
/// the [`EventRefusal`] of [`Delta::of`].
pub fn changed<R: Record>(header: Header, before: &R, after: &R) -> Result<Pending, EventRefusal> {
    record(header, Some(before), after)?.ok_or(EventRefusal::Unchanged)
}

/// Returns the uid of the context value of `variable` in `scope`, or in
/// the work plan execution `execution` when unscoped: one record per
/// variable and scope, which every set of it changes.
///
/// # Panics
///
/// Never: the root is that of a `HIER_OBJECT_ID` already checked, and an
/// extension is any string.
// NOTE: no specification governs the uid's form: our own design, a HIER_OBJECT_ID root::extension.
#[must_use]
pub fn value_uid(
    execution: &HierObjectId,
    scope: Option<&HierObjectId>,
    variable: &str,
) -> HierObjectId {
    let root = scope.unwrap_or(execution).value();
    let root = root.split_once("::").map_or(root, |(root, _)| root);
    #[expect(
        clippy::expect_used,
        reason = "the root is the root of a HIER_OBJECT_ID already checked, and an extension is any string"
    )]
    HierObjectId::new(format!("{root}::{variable}")).expect("the root should be a checked uid")
}

/// Returns the `RECORD_EVENT` of a set of the context value `value`, which
/// replaces whatever its variable held in its scope: every attribute but
/// the value, with `source` cleared when the set names none.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of [`Delta::of`].
pub fn value_set(header: Header, value: &ContextValue) -> Result<Pending, EventRefusal> {
    let mut delta = Delta::of(None, value)?.ok_or(EventRefusal::Unchanged)?;
    if value.source.is_none() {
        delta.cleared.push("source".to_owned());
    }
    event(header, Verb::Record, Some(delta))
}

/// Returns the `OCCURRENCE_EVENT` of `occurrence`.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of its attribution and of
/// `Inv_notification_kind`.
pub fn occurrence(header: Header, occurrence: Occurrence) -> Result<Pending, EventRefusal> {
    Pending::new(OccurrenceEvent {
        sequence: 0,
        time: header.time,
        source: header.attribution.source,
        actor: header.attribution.actor.map(Box::new),
        reason: header.reason.map(Box::new),
        comment: header.comment,
        authorisation: None,
        target: None,
        change: None,
        cleared: None,
        kind: occurrence.kind,
        item_execution: occurrence.item_execution,
        item_id: occurrence.item_id,
        instant: occurrence.instant.map(Box::new),
        notification: occurrence.notification.map(Box::new),
    })
}

/// Checks the invariants of the event's class.
fn check(event: &ExecutionEvent) -> Result<(), EventRefusal> {
    let (source, actor) = each!(event, event => (&event.source, event.actor.as_deref()));
    Attribution::new(source.clone(), actor.cloned())?;
    let target = target(event);
    let change = change(event);
    let cleared = cleared(event);
    // NOTE: PROC 2.0.0 draft, EXECUTION_EVENT invariants Inv_change_has_target and Inv_change_is_record.
    let changes = change.is_some() || !cleared.is_empty();
    if changes && target.is_none() {
        return Err(refusal("EXECUTION_EVENT", "Inv_change_has_target"));
    }
    let class = change
        .and_then(|change| change.get(TYPE))
        .and_then(Value::as_str);
    if let Some(change) = change
        && class.is_none_or(|class| {
            !RECORDS.contains(&class) || change.keys().any(|name| silent(class, name))
        })
    {
        return Err(refusal("EXECUTION_EVENT", "Inv_change_is_record"));
    }
    match event {
        // NOTE: PROC 2.0.0 draft, RECORD_EVENT invariant Inv_changes_something.
        ExecutionEvent::RecordEvent(_) if !changes => {
            Err(refusal("RECORD_EVENT", "Inv_changes_something"))
        }
        // NOTE: PROC 2.0.0 draft, TASK_TRANSITION_EVENT invariant Inv_target_task, with a group's mark_in_error.
        ExecutionEvent::TaskTransitionEvent(_)
            if !matches!(class, Some("TASK_EXECUTION" | "GROUP_EXECUTION"))
                || !change.is_some_and(|change| change.contains_key("state")) =>
        {
            Err(refusal("TASK_TRANSITION_EVENT", "Inv_target_task"))
        }
        // NOTE: PROC 2.0.0 draft, ALLOCATION_EVENT invariant Inv_owner_by_kind.
        ExecutionEvent::AllocationEvent(allocation)
            if matches!(allocation.kind, AllocationKind::Other(_))
                || (allocation.kind == AllocationKind::Released)
                    != cleared.iter().any(|name| name == "owner") =>
        {
            Err(refusal("ALLOCATION_EVENT", "Inv_owner_by_kind"))
        }
        ExecutionEvent::DispatchEvent(dispatch) => {
            let callback = dispatch.kind == DispatchKind::Callback;
            if callback != dispatch.outcome.is_some()
                || callback != (dispatch.source == EventSource::Callback)
            {
                return Err(refusal(
                    "DISPATCH_EVENT",
                    "outcome and source callback exactly for a callback",
                ));
            }
            Ok(())
        }
        // NOTE: PROC 2.0.0 draft, OCCURRENCE_EVENT invariants Inv_no_change and Inv_notification_kind.
        ExecutionEvent::OccurrenceEvent(occurrence)
            if target.is_some()
                || changes
                || matches!(occurrence.kind, OccurrenceKind::Other(_))
                || (occurrence.kind == OccurrenceKind::Notification)
                    != occurrence.notification.is_some() =>
        {
            Err(refusal("OCCURRENCE_EVENT", "Inv_notification_kind"))
        }
        _ => Ok(()),
    }
}

/// The record classes of rule 5.
pub const RECORDS: [&str; 7] = [
    "WORK_PLAN_EXECUTION",
    "TASK_PLAN_EXECUTION",
    "GROUP_EXECUTION",
    "TASK_EXECUTION",
    "CONTEXT_VALUE",
    "PROPOSAL",
    "HOLD",
];

/// An event the history model refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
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
    /// A status change leaves a terminal status other than to
    /// `entered_in_error`.
    #[error("no status change from {from} to {to}")]
    Status {
        /// The status before.
        from: String,
        /// The status after.
        to: String,
    },
    /// A move changes nothing of its record.
    #[error("the move changes nothing of its record")]
    Unchanged,
    /// A record does not encode as an object of its class.
    #[error("a record does not encode as an object with its _type")]
    Record,
    /// An invariant of the event's class fails.
    #[error("{class} breaks {rule}")]
    Kind {
        /// The class.
        class: &'static str,
        /// The invariant.
        rule: &'static str,
    },
}

/// Checks a lifecycle move of a task execution, or a group execution's
/// `mark_in_error`, and returns the move to record once the record has
/// taken its state.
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
    step: &Move<'_>,
    header: &Header,
    proposal: Option<HierObjectId>,
) -> Result<Moved, EventRefusal> {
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
    Ok(Moved {
        transition: verb.clone(),
        proposal,
        to,
    })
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

fn refusal(class: &'static str, rule: &'static str) -> EventRefusal {
    EventRefusal::Kind { class, rule }
}
