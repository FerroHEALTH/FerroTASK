// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's own moves after a reach or an end (PROC 2.0.0 draft,
//! "Phases", "Availability" and "Aggregate state").
//!
//! The module is pure. [`enable`] enables a reached task with no start
//! condition, [`aggregate()`] gives a group execution its state from its
//! member executions with the open ones its end closes, [`next`] names the
//! member of a sequential group that is reached next, [`close`] ends the
//! open tasks a join closes, and [`plan_status`] gives a task plan
//! execution the status its body group's state implies. [`group_moved`]
//! and [`plan_moved`] record each aggregate change with its event. The
//! caller reads the records, writes what these return and runs the step
//! again for each record that moved, in the transaction of the move that
//! caused it.

use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution as Record;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;

use crate::arm::{self, ArmError};
use crate::execution::{OpenTask, Work};
use crate::exit;
use crate::group::aggregate::{
    self, Aggregate, AggregateError, Member, Progress, Shape, ShapeError,
};
use crate::history::{self, Attribution, EventRefusal, Header, Pending};
use crate::lifecycle::{self, Cause, EngineMove, Necessity, Outcome, Refusal, Task};
use crate::moves::Stamp;
use crate::moves::hold::{self, HoldRefusal, Interruption, Subject};
use crate::phase;
use crate::repeat::instances::{self, JoinError};

/// A step the engine cannot take over the records it was given.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AdvanceError {
    /// A task group's shape breaks the draft's invariants.
    #[error(transparent)]
    Shape(#[from] ShapeError),
    /// The members' states do not aggregate.
    #[error(transparent)]
    Aggregate(#[from] AggregateError),
    /// A parallel repeat's instances do not join.
    #[error(transparent)]
    Join(#[from] JoinError),
    /// A state is outside `TASK_STATE`.
    #[error(transparent)]
    State(#[from] Refusal),
    /// A member's end time is no instant.
    #[error("a member's end time is no instant")]
    Instant(#[from] ArmError),
    /// The history model refuses an event.
    #[error(transparent)]
    Event(#[from] EventRefusal),
    /// A hold the draft refuses on a closed task.
    #[error("the closed task {task:?} cannot be held")]
    Hold {
        /// The task execution.
        task: HierObjectId,
        /// Why.
        #[source]
        refusal: Box<HoldRefusal>,
    },
}

/// Enables the reached `planned` task `task` of `item` ("Availability").
///
/// Its place is reached, so with no `start` on its item and no
/// `earliest_start` nothing else gates it. Returns `None` for a task that
/// waits.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of a move the transition table refuses.
pub fn enable(
    task: &TaskExecution,
    item: &PlanItem,
    facts: Task,
    now: &ZonedDateTime,
) -> Result<Option<(TaskExecution, Pending)>, EventRefusal> {
    if task.state != TaskState::Planned
        || phase::start_of(item).is_some()
        || task.earliest_start.is_some()
    {
        return Ok(None);
    }
    arm::enable(task, facts, Attribution::system(), now).map(Some)
}

/// A group's aggregate state with the open member executions its end
/// closes.
#[derive(Debug, Clone, PartialEq)]
pub struct Aggregated {
    /// The group's state.
    pub state: TaskState,
    /// The open member executions the engine now ends, in member order.
    pub close: Vec<HierObjectId>,
}

/// The parts of a record the aggregate rules read.
struct View<'a> {
    uid: &'a HierObjectId,
    item_id: &'a str,
    parent: Option<&'a HierObjectId>,
    number: i32,
    state: &'a TaskState,
    available: bool,
    started: bool,
    end: Option<&'a str>,
}

fn view(record: &Record) -> View<'_> {
    match record {
        Record::TaskExecution(task) => View {
            uid: &task.uid,
            item_id: &task.item_id,
            parent: task.parent.as_ref(),
            number: task.execution_number,
            state: &task.state,
            available: task.available_time.is_some(),
            started: task.start_time.is_some(),
            end: task.end_time.as_deref().map(|time| time.value.as_str()),
        },
        Record::GroupExecution(group) => View {
            uid: &group.uid,
            item_id: &group.item_id,
            parent: group.parent.as_ref(),
            number: group.execution_number,
            state: &group.state,
            available: group.available_time.is_some(),
            started: group.start_time.is_some(),
            end: group.end_time.as_deref().map(|time| time.value.as_str()),
        },
    }
}

/// The member items of `group` in order: its members, then the
/// discretionary items `execution` added, each once.
#[must_use]
pub fn members<'a>(group: &'a TaskGroup, execution: &GroupExecution) -> Vec<&'a PlanItem> {
    let mut items: Vec<&PlanItem> = group.members.iter().collect();
    for added in execution.added_items.iter().flatten() {
        if items.iter().any(|item| phase::item_id(item) == added) {
            continue;
        }
        if let Some(offer) = group
            .discretionary_items
            .iter()
            .flatten()
            .find(|offer| phase::item_id(&offer.item) == added)
        {
            items.push(&offer.item);
        }
    }
    items
}

/// Whether `item` is required (`PLAN_ITEM.required`).
#[must_use]
pub fn necessity(item: &PlanItem) -> Necessity {
    let required = match item {
        PlanItem::ChoiceGroup(item) => item.required,
        PlanItem::DecisionTask(item) => item.required,
        PlanItem::ExternalRequestTask(item) => item.required,
        PlanItem::HandOffTask(item) => item.required,
        PlanItem::PerformableTask(item) => item.required,
        PlanItem::SubPlanTask(item) => item.required,
        PlanItem::SystemRequestTask(item) => item.required,
        PlanItem::TaskGroup(item) => item.required,
    };
    // NOTE: PROC 2.0.0 draft, PLAN_ITEM.required: absent is True.
    if required == Some(false) {
        Necessity::Optional
    } else {
        Necessity::Required
    }
}

/// One execution as the aggregate rules read a member.
fn member(view: &View<'_>, required: Necessity) -> Result<Member, AdvanceError> {
    let progress = if view.started {
        Progress::Started
    } else if view.available {
        Progress::Enabled
    } else {
        Progress::NotEnabled
    };
    // NOTE: PROC 2.0.0 draft, ITEM_EXECUTION: `end_time` is the time the execution ended, which
    // orders the ends the aggregate rules compare.
    let ended_at = view
        .end
        .map(|end| {
            arm::instant(
                &openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime {
                    value: end.to_owned(),
                },
            )
        })
        .transpose()?
        .map(jiff::Timestamp::as_microsecond);
    Ok(Member {
        state: view.state.clone(),
        required,
        progress,
        ended_at,
    })
}

/// A member item's state over its executions under one group, with the
/// open executions its end closes; a sequential repeat whose latest
/// iteration is among `deferred` is open.
fn member_of(
    item: &PlanItem,
    executions: &[View<'_>],
    deferred: &[HierObjectId],
) -> Result<(Member, Vec<HierObjectId>), AdvanceError> {
    let required = necessity(item);
    if executions.is_empty() {
        return Ok((unreached(required), Vec::new()));
    }
    if let Some(repeat) = phase::repeat_of(item).filter(|repeat| repeat.parallel == Some(true)) {
        let mut instances: Vec<&View<'_>> = executions.iter().collect();
        instances.sort_by_key(|view| view.number);
        let members = instances
            .iter()
            .map(|view| member(view, required))
            .collect::<Result<Vec<_>, _>>()?;
        let joined = instances::join(repeat, &members)?;
        let close = joined
            .close
            .iter()
            .filter_map(|index| instances.get(*index).map(|view| view.uid.clone()))
            .collect();
        let progress = members
            .iter()
            .map(|member| member.progress)
            .max()
            .unwrap_or(Progress::NotEnabled);
        let ended_at = members.iter().filter_map(|member| member.ended_at).max();
        return Ok((
            Member {
                state: joined.state,
                required,
                progress,
                ended_at,
            },
            close,
        ));
    }
    match executions.iter().max_by_key(|view| view.number) {
        Some(latest) if deferred.contains(latest.uid) => {
            // NOTE: PROC 2.0.0 draft, REPEAT_SPEC: an unknown until_condition defers the next
            // iteration, so the repeated item stays open between its iterations.
            let ended = member(latest, required)?;
            Ok((
                Member {
                    state: TaskState::Planned,
                    required,
                    progress: ended.progress,
                    ended_at: None,
                },
                Vec::new(),
            ))
        }
        Some(latest) => Ok((member(latest, required)?, Vec::new())),
        None => Ok((unreached(required), Vec::new())),
    }
}

/// A member not yet reached, a parallel repeat's included: `planned`.
fn unreached(required: Necessity) -> Member {
    Member {
        state: TaskState::Planned,
        required,
        progress: Progress::NotEnabled,
        ended_at: None,
    }
}

/// The views of the executions of `item_id` directly under `group`.
fn under<'a>(records: &[&'a Record], group: &HierObjectId, item_id: &str) -> Vec<View<'a>> {
    records
        .iter()
        .map(|record| view(record))
        .filter(|view| view.parent == Some(group) && view.item_id == item_id)
        .collect()
}

/// The executions directly under a group execution, read once and held by
/// item id, so each member's are found without scanning every record.
struct Children<'a> {
    views: Vec<View<'a>>,
}

impl<'a> Children<'a> {
    /// The views of the records of `records` whose parent is `group`, in
    /// record order within each item.
    fn of(records: &[&'a Record], group: &HierObjectId) -> Self {
        let mut views: Vec<View<'a>> = records
            .iter()
            .map(|record| view(record))
            .filter(|view| view.parent == Some(group))
            .collect();
        views.sort_by(|a, b| a.item_id.cmp(b.item_id));
        Self { views }
    }

    /// The executions of the member `item_id`.
    fn member(&self, item_id: &str) -> &[View<'a>] {
        let start = self.views.partition_point(|view| view.item_id < item_id);
        let end = self.views.partition_point(|view| view.item_id <= item_id);
        self.views.get(start..end).unwrap_or_default()
    }
}

/// Returns the aggregate state of the group execution `execution` of `item`.
///
/// `records` are the item executions of its task plan execution, and
/// `deferred` the ended iterations whose sequential repeat waits on an
/// unknown `until_condition`, each of which keeps its member open. The
/// result names the open member executions the group's end closes. It is
/// `None` for a choice group with no chosen branch, whose state the choice
/// itself moves.
///
/// # Errors
///
/// Returns an [`AdvanceError`] for a group shape, a member state or an
/// end time the rules cannot read.
pub fn aggregate(
    item: &PlanItem,
    execution: &GroupExecution,
    records: &[&Record],
    deferred: &[HierObjectId],
) -> Result<Option<Aggregated>, AdvanceError> {
    match item {
        PlanItem::TaskGroup(group) => {
            aggregate_group(group, execution, records, deferred).map(Some)
        }
        PlanItem::ChoiceGroup(choice) => {
            let Some(chosen) = &execution.chosen_branch else {
                return Ok(None);
            };
            let Some(body) = choice
                .branches
                .iter()
                .find(|branch| &branch.id == chosen)
                .map(|branch| phase::item_id(&branch.body))
            else {
                return Ok(None);
            };
            let executions = under(records, &execution.uid, body);
            let Some(latest) = executions.iter().max_by_key(|view| view.number) else {
                return Ok(None);
            };
            let state = aggregate::choice(&aggregate::ChoiceStatus::Chosen(latest.state.clone()))?;
            Ok(Some(Aggregated {
                state,
                close: Vec::new(),
            }))
        }
        _ => Ok(None),
    }
}

/// Returns the aggregate state of the execution `execution` of the task
/// group `group`, as [`aggregate()`] does for a `TASK_GROUP` item; a task
/// plan's body is such a group with no item of its own.
///
/// # Errors
///
/// Returns an [`AdvanceError`] for a group shape, a member state or an
/// end time the rules cannot read.
pub fn aggregate_group(
    group: &TaskGroup,
    execution: &GroupExecution,
    records: &[&Record],
    deferred: &[HierObjectId],
) -> Result<Aggregated, AdvanceError> {
    let children = Children::of(records, &execution.uid);
    let mut members = Vec::new();
    let mut open = Vec::new();
    for member in self::members(group, execution) {
        let executions = children.member(phase::item_id(member));
        let (read, close) = member_of(member, executions, deferred)?;
        members.push(read);
        open.push((executions, close));
    }
    let Aggregate { state, close } = match Shape::of(group)? {
        Shape::Sequential => aggregate::sequential(&members)?,
        Shape::Parallel(join) => aggregate::parallel(join, &members)?,
    };
    let mut closed: Vec<HierObjectId> = close
        .iter()
        .filter_map(|index| open.get(*index))
        .flat_map(|(executions, _)| executions.iter())
        .filter(|view| lifecycle::outcome(view.state).is_ok_and(|outcome| outcome == Outcome::Open))
        .map(|view| view.uid.clone())
        .collect();
    for (_, close) in open {
        closed.extend(close);
    }
    Ok(Aggregated {
        state,
        close: closed,
    })
}

/// Returns the member of the sequential group `execution` reached now.
///
/// It is the first member with no execution under the group, once every
/// member before it has ended ("Phases", Activation: "the next member of a
/// sequential group when the previous ends"). It is `None` for a parallel
/// group, an ended group, or while a member is open, a sequential repeat
/// whose latest iteration is among `deferred` included.
///
/// # Errors
///
/// Returns [`AdvanceError::State`] for a state outside `TASK_STATE`.
pub fn next<'a>(
    group: &'a TaskGroup,
    execution: &GroupExecution,
    records: &[&Record],
    deferred: &[HierObjectId],
) -> Result<Option<&'a PlanItem>, AdvanceError> {
    if group
        .ordering
        .as_ref()
        .is_some_and(|o| *o != GroupOrdering::Sequential)
        || lifecycle::outcome(&execution.state)?.is_terminal()
    {
        return Ok(None);
    }
    let children = Children::of(records, &execution.uid);
    for member in members(group, execution) {
        let executions = children.member(phase::item_id(member));
        let Some(latest) = executions.iter().max_by_key(|view| view.number) else {
            return Ok(Some(member));
        };
        if !lifecycle::outcome(latest.state)?.is_terminal() || deferred.contains(latest.uid) {
            return Ok(None);
        }
    }
    Ok(None)
}

/// The tasks a join closed and the holds it opened, with their events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Closed {
    /// The tasks as they became.
    pub tasks: Vec<TaskExecution>,
    /// The holds opened on a person's started task.
    pub holds: Vec<Hold>,
    /// The events, in order.
    pub events: Vec<Pending>,
}

/// Ends each open task of `scope` that a completed join closes.
///
/// A task nobody started is cancelled, a person's started task is held
/// with outcome `cancel`, and a started task of a system finishes by its
/// own end ("Aggregate state", "Interruption of underway work").
///
/// `hold_uid` mints the `uid` of each hold.
///
/// # Errors
///
/// Returns an [`AdvanceError`] for a move or a hold the draft refuses.
pub fn close(
    scope: &[OpenTask<'_>],
    work_plan_execution: &HierObjectId,
    now: &ZonedDateTime,
    hold_uid: &mut dyn FnMut() -> HierObjectId,
) -> Result<Closed, AdvanceError> {
    let header = Header::new(now, Attribution::system());
    let cause = Cause::Engine(EngineMove::JoinCompleted);
    let mut closed = Closed::default();
    for open in scope {
        let task = open.execution;
        if exit::ended(&task.state)? {
            continue;
        }
        let started = matches!(task.state, TaskState::Underway | TaskState::Suspended);
        match (started, open.work) {
            (false, _) => {
                let (moved, event) = exit::moved(
                    task,
                    exit::item(open),
                    &TaskTransition::Cancel,
                    &cause,
                    &header,
                    None,
                )?;
                closed.events.push(event);
                closed.tasks.push(moved);
            }
            (true, Work::Person) => {
                let opened = hold::open(
                    Subject {
                        uid: hold_uid(),
                        work_plan_execution: work_plan_execution.clone(),
                        task_execution: task.uid.clone(),
                    },
                    exit::task_facts(open),
                    &task.state,
                    &Interruption::Join,
                    Stamp { sequence: 0, now },
                )
                .map_err(|refusal| AdvanceError::Hold {
                    task: task.uid.clone(),
                    refusal: Box::new(refusal),
                })?;
                closed.events.push(opened.event);
                closed.holds.push(opened.hold);
            }
            // NOTE: PROC 2.0.0 draft, "Task lifecycle, Transitions": no row lets a join end a
            // started task a system works, so it finishes by its own end.
            (true, Work::Dispatch | Work::Decision | Work::SubPlan) => {}
        }
    }
    Ok(closed)
}

/// Moves the group execution `group` to its aggregate `state` at `now`,
/// with its aggregate `TASK_TRANSITION_EVENT`, stamping the times the move
/// gives it; `None` when its state does not change.
///
/// # Errors
///
/// Returns an [`AdvanceError`] for a state outside `TASK_STATE` and an
/// event the history model refuses.
pub fn group_moved(
    group: &GroupExecution,
    state: TaskState,
    now: &ZonedDateTime,
) -> Result<Option<(GroupExecution, Pending)>, AdvanceError> {
    if group.state == state {
        return Ok(None);
    }
    let header = Header::new(now, Attribution::system());
    let time = || Some(Box::new(header.time().clone()));
    let mut moved = group.clone();
    match lifecycle::outcome(&state)? {
        Outcome::Open => {
            if state == TaskState::Available && moved.available_time.is_none() {
                moved.available_time = time();
            }
            if matches!(state, TaskState::Underway | TaskState::Suspended)
                && moved.start_time.is_none()
            {
                moved.start_time = time();
            }
        }
        _ => moved.end_time = time(),
    }
    moved.state = state;
    let event = history::changed(
        header,
        &ItemExecution::GroupExecution(Box::new(group.clone())),
        &ItemExecution::GroupExecution(Box::new(moved.clone())),
    )?;
    Ok(Some((moved, event)))
}

/// Returns the status a started task plan takes from its body's `state`.
///
/// It is `active` while the body is open, `suspended` while it is
/// suspended, and the body's end read through the plan outcome table the
/// other way ("Aggregate state", Task plan).
///
/// # Errors
///
/// Returns [`AdvanceError::State`] for a state outside `TASK_STATE`.
pub fn plan_status(body: &TaskState) -> Result<ExecutionStatus, AdvanceError> {
    lifecycle::outcome(body)?;
    Ok(match body {
        TaskState::Planned | TaskState::Available | TaskState::Underway => ExecutionStatus::Active,
        TaskState::Suspended => ExecutionStatus::Suspended,
        TaskState::Completed => ExecutionStatus::Completed,
        TaskState::Cancelled => ExecutionStatus::Cancelled,
        TaskState::Abandoned => ExecutionStatus::Abandoned,
        TaskState::Failed => ExecutionStatus::Failed,
        TaskState::EnteredInError => ExecutionStatus::EnteredInError,
        TaskState::Other(other) => return Err(Refusal::NotAState(other.as_str().to_owned()).into()),
    })
}

/// Moves the started task plan execution `plan` to the status its body's
/// `state` gives at `now`, with its `RECORD_EVENT`; `None` when
/// its status does not change.
///
/// # Errors
///
/// Returns an [`AdvanceError`] for a state outside `TASK_STATE` and an
/// event the history model refuses.
pub fn plan_moved(
    plan: &TaskPlanExecution,
    body: &TaskState,
    now: &ZonedDateTime,
) -> Result<Option<(TaskPlanExecution, Pending)>, AdvanceError> {
    let status = plan_status(body)?;
    if plan.status == status {
        return Ok(None);
    }
    let header = Header::new(now, Attribution::system());
    let mut moved = plan.clone();
    if lifecycle::outcome(body)?.is_terminal() {
        moved.end_time = Some(Box::new(header.time().clone()));
    }
    moved.status = status;
    let event = history::changed(header, plan, &moved)?;
    Ok(Some((moved, event)))
}
