// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The PROC 2.0.0 operations that retry a task and end an execution.
//!
//! They are `retry`, `cancel_execution`, `abandon_execution` and
//! `replace_execution` ("Retry", "Ending an execution", "Running executions
//! and new definition versions", "Execution operations", "Task
//! operations").
//!
//! The module is pure. Each operation reads the execution records it
//! changes and returns the records as they become with the history events
//! that record the change, in the order they happen. The caller writes both
//! in one transaction ("Service model": "Every operation that changes an
//! execution appends its events to the history in one atomic step with the
//! change"); every event's `sequence` is 0 until the history assigns it.
//! Every move of a task is checked against [`crate::lifecycle`].

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::dispatch_event::DispatchEvent;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::{
    ExecutionStatusEvent, ExecutionStatusEventData,
};
use openehr_proc::draft::proc_2_0::history::item_execution_created_event::ItemExecutionCreatedEvent;
use openehr_proc::draft::proc_2_0::history::structure_event::StructureEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_proc::draft::proc_2_0::history::task_transition_event::{
    TaskTransitionEvent, TaskTransitionEventData,
};
use openehr_proc::draft::proc_2_0::history::work_plan_execution_created_event::WorkPlanExecutionCreatedEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use crate::lifecycle::{
    self, Cause, Commits, Enclosing, EngineMove, Item, Necessity, Refusal, RetryRefusal, Task,
    WorkedBy,
};
use crate::moves::hold::{self, ExecutionEnd, Subject};

/// How the caller of an operation is recorded ("Service model").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A person: `source` `performer`.
    Performer,
    /// A system under its own identity: `source` `service`.
    Service,
}

impl Source {
    /// Returns the `EVENT_SOURCE` an event the caller causes is recorded with.
    #[must_use]
    pub fn event_source(self) -> EventSource {
        match self {
            Self::Performer => EventSource::Performer,
            Self::Service => EventSource::Service,
        }
    }
}

/// The authenticated caller of an operation, the `actor` of its events.
#[derive(Debug, Clone, PartialEq)]
pub struct Caller {
    /// How the caller is recorded.
    pub source: Source,
    /// The caller's identity, an identifier only.
    pub actor: PartyProxy,
}

/// What an operation records about one act: who, when and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Act<'a> {
    /// The caller.
    pub caller: &'a Caller,
    /// The instant the operation takes effect.
    pub at: &'a Iso8601DateTime,
    /// The coded reason the caller gave.
    pub reason: Option<&'a DvCodedText>,
}

/// The fields every event of an act shares.
pub(crate) struct Header {
    pub(crate) time: Iso8601DateTime,
    pub(crate) source: EventSource,
    pub(crate) actor: Option<Box<PartyProxy>>,
    pub(crate) reason: Option<Box<DvCodedText>>,
}

impl Act<'_> {
    pub(crate) fn header(&self) -> Header {
        Header {
            time: self.at.clone(),
            source: self.caller.source.event_source(),
            actor: Some(Box::new(self.caller.actor.clone())),
            reason: self.reason.map(|reason| Box::new(reason.clone())),
        }
    }
}

/// Whether a later execution of the item already retries the one asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    /// No execution names it in `retry_of`.
    Latest,
    /// An execution names it in `retry_of`: the group counts that one in
    /// its place.
    Retried,
}

/// A `retry` of one terminal task execution.
#[derive(Debug, Clone, PartialEq)]
pub struct Retry<'a> {
    /// The task execution to retry.
    pub old: &'a TaskExecution,
    /// The status of its work plan execution.
    pub execution: &'a ExecutionStatus,
    /// Whether its enclosing group execution is open.
    pub enclosing: Enclosing,
    /// Whether it was retried already.
    pub attempt: Attempt,
    /// The next execution number of the item within its plan execution.
    pub number: i32,
    /// The new execution's `uid`.
    pub uid: HierObjectId,
    /// Who retries it, when and why.
    pub act: Act<'a>,
}

/// A retry the operation refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RetryError {
    /// The lifecycle's "Retry" rule refuses it.
    #[error(transparent)]
    Lifecycle(#[from] RetryRefusal),
    /// The work plan execution is suspended, and creates no item execution.
    #[error("the work plan execution is suspended")]
    Suspended,
    /// The work plan execution is not active.
    #[error("the work plan execution is {}", .0.as_str())]
    NotActive(ExecutionStatus),
    /// A later execution already retries the task execution.
    #[error("the task execution was retried already")]
    Retried,
    /// The execution number is not past the one retried.
    #[error("execution number {number} does not follow {old}")]
    Number {
        /// The number given.
        number: i32,
        /// The retried execution's number.
        old: i32,
    },
}

/// The task execution a retry creates and the event that records it.
#[derive(Debug, Clone, PartialEq)]
pub struct Retried {
    /// The new task execution, in `planned`.
    pub execution: TaskExecution,
    /// Its `ITEM_EXECUTION_CREATED_EVENT`.
    pub event: ItemExecutionCreatedEvent,
}

/// Retries a terminal task execution as a new execution of its item.
///
/// The old execution keeps its state. The new one has the next execution
/// number, `retry_of` naming the old one and the old one's group,
/// iteration, focus, patient and priority, and is created in `planned`.
///
/// # Errors
///
/// Returns a [`RetryError`] for an execution that is not active, a task
/// the "Retry" rule refuses, one retried already, and a number that does
/// not follow the old one's.
pub fn retry(retry: &Retry<'_>) -> Result<Retried, RetryError> {
    match retry.execution {
        ExecutionStatus::Active => {}
        // NOTE: PROC 2.0.0 draft, "Aggregate state", "Suspending an execution": while suspended
        // the engine creates no item execution.
        ExecutionStatus::Suspended => return Err(RetryError::Suspended),
        status => return Err(RetryError::NotActive(status.clone())),
    }
    let task = Item::Task(Task {
        worked_by: WorkedBy::System,
        commits: Commits::NotToEhr,
    });
    let state = lifecycle::retry(task, &retry.old.state, retry.enclosing)?;
    // NOTE: PROC 2.0.0 draft, "Retry": the group counts the new execution in place of the old,
    // so an execution already replaced by a retry is not retried again.
    if retry.attempt == Attempt::Retried {
        return Err(RetryError::Retried);
    }
    if retry.number <= retry.old.execution_number {
        return Err(RetryError::Number {
            number: retry.number,
            old: retry.old.execution_number,
        });
    }
    Ok(renewed(
        retry.old,
        retry.uid.clone(),
        retry.number,
        state,
        retry.act.header(),
    ))
}

/// The new execution of `old`'s item, numbered `number`, in `state`, with
/// `retry_of` naming `old` and the event `header` attributes.
fn renewed(
    old: &TaskExecution,
    uid: HierObjectId,
    number: i32,
    state: TaskState,
    header: Header,
) -> Retried {
    let execution = TaskExecution {
        uid,
        plan_execution: old.plan_execution.clone(),
        item_id: old.item_id.clone(),
        execution_number: number,
        iteration: old.iteration,
        parent: old.parent.clone(),
        retry_of: Some(old.uid.clone()),
        discretionary: old.discretionary,
        focus: old.focus.clone(),
        ehr_id: old.ehr_id.clone(),
        state,
        available_time: None,
        earliest_start: None,
        due_time: None,
        start_time: None,
        end_time: None,
        owner: None,
        business_status: None,
        priority: old.priority.clone(),
        priority_pinned: old.priority_pinned,
        correlation_id: None,
        dispatch_refusal: None,
        entries: None,
        reported_entries: None,
        decision_result: None,
        started_execution: None,
    };
    let event = ItemExecutionCreatedEvent {
        sequence: 0,
        time: header.time,
        source: header.source,
        actor: header.actor,
        reason: header.reason,
        comment: None,
        item_execution: execution.uid.clone(),
        item_id: execution.item_id.clone(),
        execution_number: execution.execution_number,
        transition: None,
        from_state: None,
        to_state: execution.state.clone(),
        entries: None,
        proposal: None,
        plan_execution: execution.plan_execution.clone(),
        is_group: false,
        iteration: execution.iteration,
        parent: execution.parent.clone(),
        retry_of: execution.retry_of.clone(),
        discretionary: execution.discretionary,
        focus: execution.focus.clone(),
        ehr_id: execution.ehr_id.clone(),
        priority: execution.priority.clone(),
        earliest_start: None,
        due_time: None,
    };
    Retried { execution, event }
}

/// A required item execution marked `entered_in_error`, to create again.
#[derive(Debug, Clone, PartialEq)]
pub struct Recreate<'a> {
    /// The execution marked `entered_in_error`.
    pub old: &'a TaskExecution,
    /// The status of its work plan execution.
    pub execution: &'a ExecutionStatus,
    /// Whether its item is required.
    pub required: Necessity,
    /// Whether its enclosing group execution is open.
    pub enclosing: Enclosing,
    /// The next execution number of the item within its plan execution.
    pub number: i32,
    /// The new execution's `uid`.
    pub uid: HierObjectId,
    /// The instant of the mark.
    pub at: &'a Iso8601DateTime,
}

/// Creates the new execution the engine makes for an item execution
/// marked `entered_in_error`, or `None` when it makes none.
///
/// A required item whose enclosing group is open gets a new execution in
/// `planned`, as for a retry, recorded with `source` `system`; an optional
/// item, or one whose group has ended, gets none, and nothing is created
/// while the work plan execution is not active.
///
/// # Errors
///
/// Returns [`RetryError::Number`] for a number that does not follow the old
/// one's.
pub fn recreate(recreate: &Recreate<'_>) -> Result<Option<Retried>, RetryError> {
    // NOTE: PROC 2.0.0 draft, "Entered in error": a required item is created again while its group is open.
    let Some(state) = lifecycle::after_entered_in_error(recreate.required, recreate.enclosing)
    else {
        return Ok(None);
    };
    if *recreate.execution != ExecutionStatus::Active {
        return Ok(None);
    }
    if recreate.number <= recreate.old.execution_number {
        return Err(RetryError::Number {
            number: recreate.number,
            old: recreate.old.execution_number,
        });
    }
    let header = Header {
        time: recreate.at.clone(),
        source: EventSource::System,
        actor: None,
        reason: None,
    };
    Ok(Some(renewed(
        recreate.old,
        recreate.uid.clone(),
        recreate.number,
        state,
        header,
    )))
}

/// The operation that ends an execution.
#[derive(Debug, Clone, PartialEq)]
pub enum Ending {
    /// `cancel_execution`.
    Cancel,
    /// `abandon_execution`.
    Abandon,
    /// `replace_execution`, by the execution of this `uid`.
    Replace(HierObjectId),
}

impl Ending {
    /// Returns the status the execution and its open plans take.
    #[must_use]
    pub fn status(&self) -> ExecutionStatus {
        match self {
            Self::Cancel => ExecutionStatus::Cancelled,
            Self::Abandon | Self::Replace(_) => ExecutionStatus::Abandoned,
        }
    }

    /// Returns the outcome of the hold on a person's started task
    /// ("Interruption of underway work").
    #[must_use]
    pub fn hold_outcome(&self) -> TaskTransition {
        ExecutionEnd::from(self).outcome()
    }
}

impl From<&Ending> for ExecutionEnd {
    fn from(ending: &Ending) -> Self {
        match ending {
            Ending::Cancel => Self::Cancel,
            Ending::Abandon => Self::Abandon,
            Ending::Replace(_) => Self::Replace,
        }
    }
}

/// Who does an open task's work, as an execution's end reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// A person.
    Person,
    /// A dispatch target the task waits on for a callback.
    Dispatch,
    /// A task plan of this execution, started by a sub-plan task.
    SubPlan,
    /// A decision module the engine evaluates.
    Decision,
}

/// One open task execution of the execution being ended.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenTask<'a> {
    /// The task execution.
    pub execution: &'a TaskExecution,
    /// Who does its work.
    pub work: Work,
    /// Whether it commits to an EHR.
    pub commits: Commits,
}

/// An execution's end the operation refuses.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EndError {
    /// The work plan execution has ended.
    #[error("the work plan execution has ended as {}", .0.as_str())]
    Ended(ExecutionStatus),
    /// A status is outside the `EXECUTION_STATUS` set.
    #[error("{0:?} is not an EXECUTION_STATUS")]
    NotAStatus(String),
    /// A task execution given as open is terminal.
    #[error("task execution {} is not open", .0.value())]
    NotOpen(HierObjectId),
    /// A dispatch task that waits for a callback has no correlation id.
    #[error("dispatch task execution {} has no correlation id", .0.value())]
    NoCorrelation(HierObjectId),
    /// The lifecycle table refuses a task's move.
    #[error("task execution {}: {refusal}", .task.value())]
    Move {
        /// The task execution.
        task: HierObjectId,
        /// The refusal.
        refusal: Refusal,
    },
}

/// An execution as an end leaves it, with the events in the order they
/// happen.
#[derive(Debug, Clone, PartialEq)]
pub struct Ended {
    /// The work plan execution.
    pub execution: WorkPlanExecution,
    /// The task plan executions that were open.
    pub plans: Vec<TaskPlanExecution>,
    /// The task executions that moved.
    pub tasks: Vec<TaskExecution>,
    /// The holds opened on a person's started tasks.
    pub holds: Vec<Hold>,
    /// The events.
    pub events: Vec<ExecutionEvent>,
}

/// Ends `execution` by `ending`: `cancel_execution`, `abandon_execution`,
/// or the old half of `replace_execution`.
///
/// The work plan execution and each open plan of `plans` take the
/// operation's status. Each task of `tasks` ends as "Ending an execution"
/// gives: one nobody started, a started decision task and a callback wait
/// are cancelled, a sub-plan task takes its plan's status, and a person's
/// started task is held under a hold whose `uid` `hold_uid` mints. Group
/// executions take their state from their members and are not moved here.
///
/// # Errors
///
/// Returns an [`EndError`] for an execution that has ended, a task that is
/// not open, a callback wait with no correlation id, and a move the
/// lifecycle table refuses.
pub fn end(
    execution: &WorkPlanExecution,
    plans: &[TaskPlanExecution],
    tasks: &[OpenTask<'_>],
    ending: &Ending,
    act: &Act<'_>,
    hold_uid: &mut dyn FnMut() -> HierObjectId,
) -> Result<Ended, EndError> {
    if !status_open(&execution.status).map_err(EndError::NotAStatus)? {
        return Err(EndError::Ended(execution.status.clone()));
    }
    let status = ending.status();
    let mut ended = Ended {
        execution: execution.clone(),
        plans: Vec::new(),
        tasks: Vec::new(),
        holds: Vec::new(),
        events: Vec::new(),
    };
    for open in tasks {
        end_task(open, ending, act, &mut ended, hold_uid)?;
    }
    for plan in plans {
        if !status_open(&plan.status).map_err(EndError::NotAStatus)? {
            continue;
        }
        let mut plan = plan.clone();
        ended
            .events
            .push(status_event(act, &plan.uid, &plan.status, &status, None));
        plan.status = status.clone();
        plan.end_time = Some(Box::new(act.at.clone()));
        ended.plans.push(plan);
    }
    let related = match ending {
        Ending::Replace(by) => Some(by.clone()),
        Ending::Cancel | Ending::Abandon => None,
    };
    ended.events.push(status_event(
        act,
        &execution.uid,
        &execution.status,
        &status,
        related.clone(),
    ));
    ended.execution.status = status;
    ended.execution.termination_time = Some(Box::new(act.at.clone()));
    ended.execution.replaced_by = related;
    Ok(ended)
}

/// Whether an execution status is open; the name of a status the draft
/// does not define is the error.
pub(crate) fn status_open(status: &ExecutionStatus) -> Result<bool, String> {
    match status {
        ExecutionStatus::Planned | ExecutionStatus::Active | ExecutionStatus::Suspended => Ok(true),
        ExecutionStatus::Completed
        | ExecutionStatus::Cancelled
        | ExecutionStatus::Abandoned
        | ExecutionStatus::Failed
        | ExecutionStatus::EnteredInError => Ok(false),
        ExecutionStatus::Other(status) => Err(status.clone()),
    }
}

/// Ends one open task into `ended`.
fn end_task(
    open: &OpenTask<'_>,
    ending: &Ending,
    act: &Act<'_>,
    ended: &mut Ended,
    hold_uid: &mut dyn FnMut() -> HierObjectId,
) -> Result<(), EndError> {
    let task = open.execution;
    let refused = |refusal| EndError::Move {
        task: task.uid.clone(),
        refusal,
    };
    if lifecycle::outcome(&task.state)
        .map_err(refused)?
        .is_terminal()
    {
        return Err(EndError::NotOpen(task.uid.clone()));
    }
    let item = Item::Task(crate::exit::task_facts(open));
    let started = matches!(task.state, TaskState::Underway | TaskState::Suspended);
    let (verb, engine) = match (started, open.work) {
        (false, _) | (true, Work::Decision) => (
            TaskTransition::Cancel,
            EngineMove::ExecutionEnded(ending.status()),
        ),
        (true, Work::Dispatch) => (TaskTransition::Cancel, EngineMove::CallbackWaitEnded),
        (true, Work::SubPlan) => (
            match ending {
                Ending::Cancel => TaskTransition::Cancel,
                Ending::Abandon | Ending::Replace(_) => TaskTransition::Abandon,
            },
            EngineMove::StartedPlanEnded(ending.status()),
        ),
        (true, Work::Person) => {
            hold(open, ending, act, ended, hold_uid());
            return Ok(());
        }
    };
    let cause = Cause::Engine(engine);
    let to = lifecycle::transition(item, &task.state, &verb, &cause).map_err(refused)?;
    let header = act.header();
    if lifecycle::sends_cancellation(&task.state, &cause) {
        let correlation_id = task
            .correlation_id
            .clone()
            .ok_or_else(|| EndError::NoCorrelation(task.uid.clone()))?;
        let header = act.header();
        ended
            .events
            .push(ExecutionEvent::DispatchEvent(Box::new(DispatchEvent {
                sequence: 0,
                time: header.time,
                source: header.source,
                actor: header.actor,
                reason: header.reason,
                comment: None,
                task_execution: task.uid.clone(),
                correlation_id,
                kind: DispatchKind::CancelSent,
                outcome: None,
            })));
    }
    ended
        .events
        .push(ExecutionEvent::TaskTransitionEvent(Box::new(
            TaskTransitionEvent::TaskTransitionEvent(TaskTransitionEventData {
                sequence: 0,
                time: header.time,
                source: header.source,
                actor: header.actor,
                reason: header.reason,
                comment: None,
                item_execution: task.uid.clone(),
                item_id: task.item_id.clone(),
                execution_number: task.execution_number,
                transition: Some(verb),
                from_state: Some(task.state.clone()),
                to_state: to.clone(),
                entries: None,
                proposal: None,
            }),
        )));
    let mut task = task.clone();
    task.state = to;
    task.end_time = Some(Box::new(act.at.clone()));
    ended.tasks.push(task);
    Ok(())
}

/// Opens the hold on a person's started task, with its `hold_opened` event.
fn hold(open: &OpenTask<'_>, ending: &Ending, act: &Act<'_>, ended: &mut Ended, uid: HierObjectId) {
    let task = open.execution;
    let header = act.header();
    ended
        .events
        .push(ExecutionEvent::StructureEvent(Box::new(StructureEvent {
            sequence: 0,
            time: header.time,
            source: header.source,
            actor: header.actor,
            reason: header.reason,
            comment: None,
            kind: StructureEventKind::HoldOpened,
            item_execution: Some(task.uid.clone()),
            item_id: Some(task.item_id.clone()),
            record: Some(uid.clone()),
            code: None,
            instant: None,
        })));
    ended.holds.push(hold::record(
        Subject {
            uid,
            work_plan_execution: ended.execution.uid.clone(),
            task_execution: task.uid.clone(),
        },
        HoldCause::ExecutionEnd,
        ending.hold_outcome(),
        None,
        act.at.clone(),
    ));
}

/// An `EXECUTION_STATUS_EVENT` of one status change.
pub(crate) fn status_event(
    act: &Act<'_>,
    target: &HierObjectId,
    from: &ExecutionStatus,
    to: &ExecutionStatus,
    related_execution: Option<HierObjectId>,
) -> ExecutionEvent {
    let header = act.header();
    ExecutionEvent::ExecutionStatusEvent(Box::new(ExecutionStatusEvent::ExecutionStatusEvent(
        ExecutionStatusEventData {
            sequence: 0,
            time: header.time,
            source: header.source,
            actor: header.actor,
            reason: header.reason,
            comment: None,
            target: target.clone(),
            from_status: Some(from.clone()),
            to_status: to.clone(),
            related_execution,
        },
    )))
}

/// Whether the new definition of a replacement is loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loaded {
    /// It is loaded and in `published` or `release_candidate`.
    Usable,
    /// It is loaded in another lifecycle state.
    NotUsable,
    /// It is not loaded.
    No,
}

/// Whether the new definition names the old one's namespace, class and
/// concept, as the caller reads both identifiers by their grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Concept {
    /// The same namespace, class and concept.
    Same,
    /// Another namespace, class or concept.
    Other,
}

/// A `replace_execution`.
#[derive(Debug, Clone, PartialEq)]
pub struct Replace<'a> {
    /// The running execution.
    pub old: &'a WorkPlanExecution,
    /// Its task plan executions.
    pub plans: &'a [TaskPlanExecution],
    /// Its open task executions.
    pub tasks: &'a [OpenTask<'a>],
    /// The newer definition version.
    pub definition: &'a DefinitionId,
    /// Whether it is loaded.
    pub loaded: Loaded,
    /// Whether it is of the old definition's concept.
    pub concept: Concept,
    /// The definition versions it resolved: its `dependencies ()`.
    pub manifest: Option<Vec<DefinitionId>>,
    /// The decision module versions it resolved.
    pub modules: Option<Vec<ModuleId>>,
    /// The new execution's `uid`.
    pub uid: HierObjectId,
    /// The new execution's first history segment.
    pub history_head: HierObjectId,
    /// Who replaces it, when and why.
    pub act: Act<'a>,
}

/// A replacement the operation refuses.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ReplaceError {
    /// The new definition is not loaded.
    #[error("the new definition is not loaded")]
    NotLoaded,
    /// The new definition is not in `published` or `release_candidate`.
    #[error("the new definition is not published or a release candidate")]
    NotUsable,
    /// The new definition is of another concept or class.
    #[error("the new definition is of another concept")]
    ConceptDiffers,
    /// The new definition is the one the execution runs.
    #[error("the execution runs that definition version")]
    SameVersion,
    /// The old execution cannot end.
    #[error(transparent)]
    End(#[from] EndError),
}

/// The ended old execution and the new one that replaces it.
#[derive(Debug, Clone, PartialEq)]
pub struct Replaced {
    /// The old execution, `abandoned` with `replaced_by` naming the new.
    pub old: Ended,
    /// The new execution, in `planned` with `replaces` naming the old.
    pub new: WorkPlanExecution,
    /// The new execution's first event.
    pub created: WorkPlanExecutionCreatedEvent,
}

/// Replaces a running execution with a new one for a newer version of its
/// definition ("Running executions and new definition versions").
///
/// The old execution ends abandoned as [`end`] gives. The new one is for
/// the same subject and starts from its beginning in `planned`; the caller
/// activates it in the same transaction when the old one was active.
///
/// # Errors
///
/// Returns a [`ReplaceError`] for a definition that is not loaded or not
/// usable, of another concept, or the same version, and the [`EndError`]
/// of the old execution's end.
pub fn replace(
    replace: &Replace<'_>,
    hold_uid: &mut dyn FnMut() -> HierObjectId,
) -> Result<Replaced, ReplaceError> {
    match replace.loaded {
        Loaded::Usable => {}
        Loaded::NotUsable => return Err(ReplaceError::NotUsable),
        Loaded::No => return Err(ReplaceError::NotLoaded),
    }
    let old = replace.old;
    if replace.definition.value == old.definition.value {
        return Err(ReplaceError::SameVersion);
    }
    if replace.concept == Concept::Other {
        return Err(ReplaceError::ConceptDiffers);
    }
    let ended = end(
        old,
        replace.plans,
        replace.tasks,
        &Ending::Replace(replace.uid.clone()),
        &replace.act,
        hold_uid,
    )?;
    let new = WorkPlanExecution {
        uid: replace.uid.clone(),
        definition: replace.definition.clone(),
        manifest: replace.manifest.clone(),
        modules: replace.modules.clone(),
        subject_kind: old.subject_kind.clone(),
        subject: old.subject.clone(),
        ehr_id: old.ehr_id.clone(),
        time_zone: old.time_zone.clone(),
        encounter: old.encounter.clone(),
        based_on: old.based_on.clone(),
        part_of: old.part_of.clone(),
        replaces: Some(old.uid.clone()),
        replaced_by: None,
        status: ExecutionStatus::Planned,
        created_time: replace.act.at.clone(),
        activation_time: None,
        timeline_origin: None,
        termination_time: None,
        history_head: replace.history_head.clone(),
    };
    let header = replace.act.header();
    let created = WorkPlanExecutionCreatedEvent {
        sequence: 0,
        time: header.time,
        source: header.source,
        actor: header.actor,
        reason: header.reason,
        comment: None,
        target: new.uid.clone(),
        from_status: None,
        to_status: new.status.clone(),
        related_execution: Some(old.uid.clone()),
        definition: new.definition.clone(),
        manifest: new.manifest.clone(),
        modules: new.modules.clone(),
        subject_kind: new.subject_kind.clone(),
        subject: new.subject.clone(),
        ehr_id: new.ehr_id.clone(),
        time_zone: new.time_zone.clone(),
        encounter: new.encounter.clone(),
        based_on: new.based_on.clone(),
        part_of: new.part_of.clone(),
        replaces: new.replaces.clone(),
    };
    Ok(Replaced {
        old: ended,
        new,
        created,
    })
}
