// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Exits and the interruption of underway work (PROC 2.0.0 draft,
//! `EXIT_SPEC` and "Interruption of underway work").
//!
//! The module is pure. [`exit`] applies an exit that has triggered, or
//! that a person confirmed through its `PROPOSAL`, to the open tasks of the
//! exited item's scope: one nobody started is cancelled, or abandoned for
//! outcome `abandoned`. With `interrupting`, a person's started task is
//! held through [`crate::moves::hold::open`] and a dispatch task that waits
//! for its callback is cancelled at once with a cancellation to its
//! target; every other started task is left to finish. [`settle`] gives
//! the exited item its outcome once no task of its scope is open, with its
//! `STRUCTURE_EVENT` of kind `exited`, and [`exit`] settles at once when
//! nothing is left open. An exit armed on a task plan ends the whole plan.
//! Each step returns the records as they become with the events that
//! record them, which the caller writes in one transaction.

use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::dispatch_event::DispatchEvent;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;

use crate::execution::{OpenTask, Work};
use crate::history::{self, Attribution, EventRefusal, Header, ItemExecution, Move, Pending};
use crate::lifecycle::{self, Cause, EngineMove, Item, Task, WorkedBy};
use crate::moves::Stamp;
use crate::moves::hold::{self, HoldRefusal, Interruption, Subject};
use crate::temporal::{Duration, DurationFault};

/// The item an exit is armed on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Exited<'a> {
    /// A task, whose scope is the task itself.
    Task(&'a TaskExecution),
    /// A task group or choice group.
    Group(&'a GroupExecution),
    /// A task plan: the exit ends the whole plan.
    Plan(&'a TaskPlanExecution),
}

/// One exit as it takes effect.
#[derive(Debug, Clone)]
pub struct Exit<'a> {
    /// The exit as the definition states it.
    pub spec: &'a ExitSpec,
    /// The exited item's execution.
    pub item: Exited<'a>,
    /// Every open task execution in the item's scope: for a task, the task
    /// itself; for a group or a plan, each open task within it.
    pub scope: &'a [OpenTask<'a>],
    /// The work plan execution the holds belong to.
    pub work_plan_execution: &'a HierObjectId,
    /// Who caused it: the trigger's source, or the person who confirmed it.
    pub attribution: Attribution,
    /// The `PROPOSAL` a person confirmed, for an exit that was proposed.
    pub proposal: Option<HierObjectId>,
    /// When it takes effect.
    pub now: &'a ZonedDateTime,
}

/// An exit the engine refuses.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExitError {
    /// The outcome is outside the `EXIT_OUTCOME` set.
    #[error("{0:?} is not an EXIT_OUTCOME")]
    NotAnOutcome(String),
    /// An exit armed on a task has outcome `completed`
    /// (`TASK.Inv_no_completed_exit`).
    #[error("an exit completes only groups and plans")]
    CompletedTask,
    /// The exited item has ended.
    #[error("the exited item has ended")]
    Ended,
    /// A task execution given as open is terminal.
    #[error("task execution {} is not open", .0.value())]
    NotOpen(HierObjectId),
    /// A dispatch task that waits for its callback has no correlation id.
    #[error("dispatch task execution {} has no correlation id", .0.value())]
    NoCorrelation(HierObjectId),
    /// The exit's `hold` is no duration.
    #[error("the exit's hold is no duration")]
    Duration(#[source] DurationFault),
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

/// What an exit did.
#[derive(Debug, Clone, PartialEq)]
pub struct Exiting {
    /// The task executions it ended.
    pub tasks: Vec<TaskExecution>,
    /// The holds it opened on a person's started tasks.
    pub holds: Vec<Hold>,
    /// The task executions of its scope still open: held or left to finish.
    pub open: Vec<HierObjectId>,
    /// The events, in the order they happen.
    pub events: Vec<Pending>,
    /// The exited item with its outcome, when no task of its scope is open.
    pub settled: Option<Settled>,
}

/// The exited item as it takes its outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum SettledItem {
    /// A task, which took its outcome by its own move.
    Task,
    /// A group execution in the outcome's state.
    Group(GroupExecution),
    /// A task plan execution in the outcome's status.
    Plan(TaskPlanExecution),
}

/// An exited item that took its outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct Settled {
    /// The item as it becomes.
    pub item: SettledItem,
    /// Its state or status event, then the `exited` event.
    pub events: Vec<Pending>,
}

/// Applies `exit` to the open tasks of its scope.
///
/// `hold_uid` mints the `uid` of each hold it opens.
///
/// # Errors
///
/// Returns an [`ExitError`] for an outcome outside its set, an outcome
/// `completed` on a task, an exited item or a task of its scope that has
/// ended, a callback wait with no correlation id, a `hold` that is no
/// duration, and a hold or a move the draft refuses.
pub fn exit(
    exit: &Exit<'_>,
    hold_uid: &mut dyn FnMut() -> HierObjectId,
) -> Result<Exiting, ExitError> {
    let outcome = exit
        .spec
        .outcome
        .as_ref()
        .unwrap_or(&ExitOutcome::Cancelled);
    let verb = unstarted_verb(outcome)?;
    if matches!(exit.item, Exited::Task(_)) && *outcome == ExitOutcome::Completed {
        return Err(ExitError::CompletedTask);
    }
    if is_ended(exit.item)? {
        return Err(ExitError::Ended);
    }
    let hold = exit
        .spec
        .hold
        .as_deref()
        .map(Duration::read)
        .transpose()
        .map_err(ExitError::Duration)?;
    let engine = EngineMove::Exit(outcome.clone());
    let cause = match exit.proposal {
        Some(_) => Cause::Confirmed(engine),
        None => Cause::Engine(engine),
    };
    let header = Header::new(exit.now, exit.attribution.clone());
    let mut exiting = Exiting {
        tasks: Vec::new(),
        holds: Vec::new(),
        open: Vec::new(),
        events: Vec::new(),
        settled: None,
    };
    for open in exit.scope {
        let task = open.execution;
        if ended(&task.state)? {
            return Err(ExitError::NotOpen(task.uid.clone()));
        }
        let started = matches!(task.state, TaskState::Underway | TaskState::Suspended);
        if !started {
            let moved = moved(
                task,
                item(open),
                &verb,
                &cause,
                &header,
                exit.proposal.clone(),
            )?;
            exiting.events.push(moved.1);
            exiting.tasks.push(moved.0);
            continue;
        }
        // NOTE: PROC 2.0.0 draft, EXIT_SPEC: without `interrupting` the exit leaves started work
        // to finish, and completes when it has ended.
        if exit.spec.interrupting != Some(true) {
            exiting.open.push(task.uid.clone());
            continue;
        }
        interrupt(exit, open, hold, &mut exiting, hold_uid)?;
    }
    if exiting.open.is_empty() {
        exiting.settled = Some(settle(exit.item, outcome, exit.now)?);
    }
    Ok(exiting)
}

/// Ends or holds the started task `open` under an interrupting exit.
fn interrupt(
    exit: &Exit<'_>,
    open: &OpenTask<'_>,
    hold: Option<Duration>,
    exiting: &mut Exiting,
    hold_uid: &mut dyn FnMut() -> HierObjectId,
) -> Result<(), ExitError> {
    let task = open.execution;
    let outcome = exit
        .spec
        .outcome
        .as_ref()
        .unwrap_or(&ExitOutcome::Cancelled);
    match open.work {
        Work::Person => {
            let opened = hold::open(
                Subject {
                    uid: hold_uid(),
                    work_plan_execution: exit.work_plan_execution.clone(),
                    task_execution: task.uid.clone(),
                },
                task_facts(open),
                &task.state,
                &Interruption::Exit {
                    outcome: outcome.clone(),
                    hold,
                },
                Stamp {
                    sequence: 0,
                    now: exit.now,
                },
            )
            .map_err(|refusal| ExitError::Hold {
                task: task.uid.clone(),
                refusal,
            })?;
            exiting.events.push(Pending::new(opened.event)?);
            exiting.holds.push(opened.hold);
            exiting.open.push(task.uid.clone());
        }
        // NOTE: PROC 2.0.0 draft, "Interruption of underway work": a dispatch task that waits
        // for a callback is not held, it is ended at once and its target sent a cancellation.
        Work::Dispatch => {
            let correlation_id = task
                .correlation_id
                .clone()
                .ok_or_else(|| ExitError::NoCorrelation(task.uid.clone()))?;
            exiting
                .events
                .push(cancel_sent(task.uid.clone(), correlation_id, exit.now)?);
            let wait = Cause::Engine(EngineMove::CallbackWaitEnded);
            let system = Header::new(exit.now, Attribution::system());
            let moved = moved(
                task,
                item(open),
                &TaskTransition::Cancel,
                &wait,
                &system,
                None,
            )?;
            exiting.events.push(moved.1);
            exiting.tasks.push(moved.0);
        }
        // NOTE: PROC 2.0.0 draft, "Task lifecycle, Transitions": no row lets an exit end a
        // started decision or sub-plan task, so it finishes by its own end.
        Work::Decision | Work::SubPlan => exiting.open.push(task.uid.clone()),
    }
    Ok(())
}

/// Gives the exited `item` its `outcome` once no task of its scope is
/// open, with its state or status event and the `exited` event.
///
/// A group takes the outcome's state and a task plan its status; a task
/// took its outcome by its own move and records only the `exited` event.
///
/// # Errors
///
/// Returns [`ExitError::NotAnOutcome`] for an outcome outside its set and
/// [`ExitError::Event`] for an event the history model refuses.
pub fn settle(
    item: Exited<'_>,
    outcome: &ExitOutcome,
    now: &ZonedDateTime,
) -> Result<Settled, ExitError> {
    let state = outcome_state(outcome)?;
    let header = Header::new(now, Attribution::system());
    let mut events = Vec::new();
    let (settled, uid, item_id) = match item {
        Exited::Task(task) => (SettledItem::Task, task.uid.clone(), task.item_id.clone()),
        Exited::Group(group) => {
            let execution = ItemExecution {
                uid: group.uid.clone(),
                item_id: group.item_id.clone(),
                execution_number: group.execution_number,
            };
            events.push(history::aggregate(
                &execution,
                &group.state,
                &state,
                header.clone(),
            )?);
            let mut group = group.clone();
            group.state = state;
            group.end_time = Some(Box::new(header_time(now)));
            let uid = group.uid.clone();
            let item_id = group.item_id.clone();
            (SettledItem::Group(group), uid, item_id)
        }
        Exited::Plan(plan) => {
            let status = outcome_status(outcome)?;
            events.push(history::status(
                header.clone(),
                plan.uid.clone(),
                plan.status.clone(),
                status.clone(),
            )?);
            let mut plan = plan.clone();
            plan.status = status;
            plan.end_time = Some(Box::new(header_time(now)));
            let uid = plan.uid.clone();
            let item_id = plan.plan_id.clone();
            (SettledItem::Plan(plan), uid, item_id)
        }
    };
    events.push(history::shape(
        header,
        StructureEventKind::Exited,
        Some(uid),
        Some(item_id),
        None,
    )?);
    Ok(Settled {
        item: settled,
        events,
    })
}

/// The verb an exit applies to a task nobody started: `cancel` for
/// outcome `cancelled` or `completed`, `abandon` for `abandoned`.
fn unstarted_verb(outcome: &ExitOutcome) -> Result<TaskTransition, ExitError> {
    match outcome {
        ExitOutcome::Cancelled | ExitOutcome::Completed => Ok(TaskTransition::Cancel),
        ExitOutcome::Abandoned => Ok(TaskTransition::Abandon),
        ExitOutcome::Other(outcome) => Err(ExitError::NotAnOutcome(outcome.clone())),
    }
}

fn outcome_state(outcome: &ExitOutcome) -> Result<TaskState, ExitError> {
    match outcome {
        ExitOutcome::Completed => Ok(TaskState::Completed),
        ExitOutcome::Cancelled => Ok(TaskState::Cancelled),
        ExitOutcome::Abandoned => Ok(TaskState::Abandoned),
        ExitOutcome::Other(outcome) => Err(ExitError::NotAnOutcome(outcome.clone())),
    }
}

fn outcome_status(outcome: &ExitOutcome) -> Result<ExecutionStatus, ExitError> {
    match outcome {
        ExitOutcome::Completed => Ok(ExecutionStatus::Completed),
        ExitOutcome::Cancelled => Ok(ExecutionStatus::Cancelled),
        ExitOutcome::Abandoned => Ok(ExecutionStatus::Abandoned),
        ExitOutcome::Other(outcome) => Err(ExitError::NotAnOutcome(outcome.clone())),
    }
}

/// Whether the exited item has ended.
fn is_ended(item: Exited<'_>) -> Result<bool, ExitError> {
    match item {
        Exited::Task(task) => Ok(ended(&task.state)?),
        Exited::Group(group) => Ok(ended(&group.state)?),
        Exited::Plan(plan) => Ok(!matches!(
            plan.status,
            ExecutionStatus::Planned | ExecutionStatus::Active | ExecutionStatus::Suspended
        )),
    }
}

pub(crate) fn ended(state: &TaskState) -> Result<bool, EventRefusal> {
    lifecycle::outcome(state)
        .map(lifecycle::Outcome::is_terminal)
        .map_err(EventRefusal::Move)
}

pub(crate) fn task_facts(open: &OpenTask<'_>) -> Task {
    Task {
        worked_by: match open.work {
            Work::Person => WorkedBy::Person,
            Work::Dispatch | Work::SubPlan | Work::Decision => WorkedBy::System,
        },
        commits: open.commits,
    }
}

pub(crate) fn item(open: &OpenTask<'_>) -> Item {
    Item::Task(task_facts(open))
}

/// Applies `verb` for `cause` to `task`, returning the task as it becomes
/// and its `TASK_TRANSITION_EVENT`.
pub(crate) fn moved(
    task: &TaskExecution,
    item: Item,
    verb: &TaskTransition,
    cause: &Cause,
    header: &Header,
    proposal: Option<HierObjectId>,
) -> Result<(TaskExecution, Pending), EventRefusal> {
    let (to, event) = history::transition(
        &ItemExecution {
            uid: task.uid.clone(),
            item_id: task.item_id.clone(),
            execution_number: task.execution_number,
        },
        &Move {
            item,
            from: &task.state,
            verb,
            cause,
        },
        header.clone(),
        Vec::new(),
        proposal,
    )?;
    let mut task = task.clone();
    task.state = to;
    task.end_time = Some(Box::new(header.time().clone()));
    Ok((task, event))
}

/// Records the cancellation the engine sends a dispatch task's target when
/// it ends the task's wait at `now`, as its `cancel_sent` `DISPATCH_EVENT`.
pub(crate) fn cancel_sent(
    task_execution: HierObjectId,
    correlation_id: String,
    now: &ZonedDateTime,
) -> Result<Pending, EventRefusal> {
    Pending::new(DispatchEvent {
        sequence: 0,
        time: header_time(now),
        source: EventSource::System,
        actor: None,
        reason: None,
        comment: None,
        task_execution,
        correlation_id,
        kind: DispatchKind::CancelSent,
        outcome: None,
    })
}

pub(crate) fn header_time(now: &ZonedDateTime) -> Iso8601DateTime {
    Header::new(now, Attribution::system()).time().clone()
}
