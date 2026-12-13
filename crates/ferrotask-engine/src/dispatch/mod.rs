// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Dispatch tasks of the PROC 2.0.0 draft: hand-offs, external requests and
//! system requests, their callbacks and their callback timeouts.
//!
//! [`resolve::resolve`] reads a `DISPATCH_TASK` with its task definition into a
//! [`Dispatchable`]: whether it is blocking, its callback timeout and what
//! it sends. [`exchange::send`] makes one dispatch through the deployment's
//! [`Channel`] and moves the task by the transition table of
//! [`crate::lifecycle`]: `commence` for a blocking task, `complete` for a
//! non-blocking one, `fail` when the dispatch cannot be made. [`exchange::callback`]
//! matches a `CALLBACK_NOTIFICATION` to its open dispatch by correlation id
//! alone and applies its outcome, and [`exchange::timed_out`] and [`exchange::end_wait`] end a
//! task that waits for its callback, sending its target a cancellation.
//! Each step returns the `DISPATCH_EVENT`s it records as [`Record`]s, which
//! the history numbers and times when it appends them, and [`record`] puts
//! a dispatch's or a callback's outcome on the task execution with every
//! event to append.

pub mod arguments;
pub mod decision;
pub mod exchange;
pub mod outputs;
pub mod record;
pub mod resolve;

use std::collections::BTreeMap;
use std::fmt;

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::definition::confirmation_policy::ConfirmationPolicy;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCall;
use openehr_proc::draft::proc_2_0::definition::timeout_spec::TimeoutSpec;
use openehr_proc::draft::proc_2_0::execution::callback_outcome::CallbackOutcome;

use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::value::RawValue;

use crate::history::Verb;
use crate::lifecycle::Commits;

/// The identifier the engine sends with one dispatch and a callback names
/// it by. No two dispatches of any execution share one, a retry's included.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CorrelationId(String);

impl CorrelationId {
    /// Takes `id`.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Returns the identifier.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for CorrelationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CorrelationId({})", self.0)
    }
}

/// A dispatch task as it dispatches: its resolved attributes and its target.
#[derive(Debug, Clone, PartialEq)]
pub struct Dispatchable {
    blocking: bool,
    callback_timeout: Option<TimeoutSpec>,
    commits: Commits,
    target: Target,
}

impl Dispatchable {
    /// Returns whether the task stays underway until the work reports its
    /// outcome.
    #[must_use]
    pub fn blocking(&self) -> bool {
        self.blocking
    }

    /// Returns the bound on the wait for the outcome of a blocking task.
    #[must_use]
    pub fn callback_timeout(&self) -> Option<&TimeoutSpec> {
        self.callback_timeout.as_ref()
    }

    /// Returns whether the task commits to an EHR.
    #[must_use]
    pub fn commits(&self) -> Commits {
        self.commits
    }

    /// Returns what the dispatch sends.
    #[must_use]
    pub fn target(&self) -> &Target {
        &self.target
    }
}

/// What a dispatch sends, by the kind of dispatch task.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// A `HAND_OFF_TASK`: work passes to another performer.
    HandOff {
        /// What the receiving performer carries out.
        start: Start,
        /// The receiving performer; absent: the target plan's.
        to: Option<Box<PerformerSpec>>,
    },
    /// An `EXTERNAL_REQUEST_TASK`: a request outside the engine's control.
    ExternalRequest {
        /// The kind of request.
        request_kind: Box<DvCodedText>,
        /// The receiving organisation or service.
        recipient: Option<Box<PerformerSpec>>,
        /// The expression naming the `INSTRUCTION` the request carries out.
        order: Option<Box<ContextExpression>>,
    },
    /// A `SYSTEM_REQUEST_TASK`: a request to an application or service.
    SystemRequest {
        /// The call, never a `DECISION_CALL`.
        call: Box<SystemCall>,
        /// Whether a dispatch whose arguments rest on patient data is sent
        /// at once or proposed; absent on the task: `required`.
        confirmation: ConfirmationPolicy,
    },
}

/// What a hand-off starts.
#[derive(Debug, Clone, PartialEq)]
pub enum Start {
    /// A task plan of this work plan, by its `id`.
    Plan(String),
    /// A `WORK_PLAN` definition, executed as its own work plan execution
    /// whose `part_of` names the hand-off's task execution.
    WorkPlan {
        /// The work plan definition.
        definition: DefinitionId,
        /// The task execution the new work plan execution is part of.
        part_of: HierObjectId,
    },
}

/// One dispatch as the channel receives it. Its `Debug` rendering names
/// no argument's value.
#[derive(Clone, PartialEq)]
pub struct Request {
    /// The dispatch's correlation identifier.
    pub correlation_id: CorrelationId,
    /// The task execution that dispatches.
    pub task_execution: HierObjectId,
    /// What it sends, a hand-off's `part_of` filled in.
    pub target: Target,
    /// A system call's evaluated `input_map`.
    pub arguments: Vec<ParameterValue>,
    /// The `PROPOSAL` of kind `dispatch` whose confirmation the dispatch
    /// is, if any.
    pub proposal: Option<HierObjectId>,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("correlation_id", &self.correlation_id)
            .field("task_execution", &self.task_execution)
            .field("target", &self.target)
            .field("arguments", &Names(&self.arguments))
            .field("proposal", &self.proposal)
            .finish()
    }
}

/// The names of a call's inputs, the `Debug` rendering of its arguments.
pub(crate) struct Names<'a>(pub(crate) &'a [ParameterValue]);

impl fmt::Debug for Names<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|input| &input.name))
            .finish()
    }
}

/// The outputs a `SYSTEM_CALL`'s callback reports: one canonical JSON value
/// per parameter, by the signature's name. Its `Debug` rendering names no
/// value.
#[derive(Clone, Default)]
pub struct Values(BTreeMap<String, Box<RawValue>>);

impl Values {
    /// Takes `values`.
    #[must_use]
    pub fn new(values: BTreeMap<String, Box<RawValue>>) -> Self {
        Self(values)
    }

    /// Returns the values by parameter name.
    #[must_use]
    pub fn values(&self) -> &BTreeMap<String, Box<RawValue>> {
        &self.0
    }
}

impl PartialEq for Values {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self
                .0
                .iter()
                .zip(&other.0)
                .all(|((name, value), (other_name, other_value))| {
                    name == other_name && value.get() == other_value.get()
                })
    }
}

impl fmt::Debug for Values {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Values")
            .field(&self.0.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl serde::Serialize for Values {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for Values {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        <BTreeMap<String, Box<RawValue>> as serde::Deserialize>::deserialize(deserializer).map(Self)
    }
}

/// What the channel answers for a dispatch it accepted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Receipt {
    /// For a hand-off, the plan or work plan execution it started.
    pub started_execution: Option<HierObjectId>,
}

/// The deployment's dispatch channel: how a dispatch reaches its target and
/// how a cancellation follows it.
///
/// An implementation never answers a dispatch it could not make with a
/// receipt: every failure is [`Channel::Error`].
pub trait Channel {
    /// A dispatch or cancellation that did not reach its target.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Sends `request` once.
    fn send(&self, request: &Request) -> impl Future<Output = Result<Receipt, Self::Error>> + Send;

    /// Sends the target of the dispatch `correlation_id` a cancellation.
    fn cancel(
        &self,
        correlation_id: &CorrelationId,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// A `DISPATCH_EVENT` before the history numbers and times it.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// The task execution.
    pub task_execution: HierObjectId,
    /// The dispatch's correlation identifier.
    pub correlation_id: CorrelationId,
    /// What happened.
    pub kind: DispatchKind,
    /// For a callback, the outcome it reported.
    pub outcome: Option<CallbackOutcome>,
    /// What caused it.
    pub source: EventSource,
}

impl Record {
    /// Returns the verb of its `DISPATCH_EVENT`.
    #[must_use]
    pub fn verb(&self) -> Verb {
        Verb::Dispatch {
            correlation_id: self.correlation_id.as_str().to_owned(),
            kind: self.kind.clone(),
            outcome: self.outcome.clone(),
        }
    }
}
