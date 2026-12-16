// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's own moves after a reach or an end, applied through the
//! store (PROC 2.0.0 draft, "Phases", "Availability" and "Aggregate
//! state"; `docs/architecture.md` section 8.2).
//!
//! `after` is the step every task move runs beside the timing step: each
//! enclosing group takes its aggregate state, closing the open members a
//! completed join ends, a sequential group reaches its next member once
//! the previous one ended, a task plan execution follows its body, and the
//! work plan execution terminates once its top-level plans have ended.
//! `enable_reached` enables each reached task with no start condition in
//! the write that reached it. Each runs in the transaction of the move
//! that caused it, reads the records again there, and lets
//! [`ferrotask_engine::advance`] decide.

use ferrotask_engine::advance::{self, AdvanceError, Aggregated};
use ferrotask_engine::arm;
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::execution::{Act, OpenTask};
use ferrotask_engine::history::{Header, Pending};
use ferrotask_engine::lifecycle;
use ferrotask_engine::phase::termination::HandOffs;
use ferrotask_engine::phase::{self, Place};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use uuid::Uuid;

use crate::appointment::Booked;
use crate::execution::{Change, ExecutionError};
use crate::executor::{ExecutorError, minter};
use crate::timing::{self, Resolving};
use crate::transition::Recording;
use crate::unit::{State, Unit};
use crate::watch::arm_reach;

impl From<AdvanceError> for ExecutorError {
    fn from(error: AdvanceError) -> Self {
        Self::Advance(Box::new(error))
    }
}

/// The step after the move of an item execution at `moved`, its place,
/// that the engine's own rules make, in its transaction: the aggregate
/// state of each enclosing group, the next member of a sequential group,
/// the status of its task plan execution and the end of the work plan
/// execution. Returns the tasks those moved.
///
/// # Errors
///
/// Returns [`ExecutorError::Advance`] for a step the engine cannot take,
/// [`ExecutorError::Reach`] for a next member whose focus or parallel
/// instances `cdr` cannot resolve, and another [`ExecutorError`] when a
/// read or write fails; the caller rolls the transaction back.
pub(crate) async fn after<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    moved: Place<'_>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let mut more = Vec::new();
    let mut current = moved.parent.cloned();
    let mut body_moved = false;
    while let Some(uid) = current {
        let state = tx.state(execution_id, recording.keys()).await?;
        if !running(&state.work_plan.record.status) {
            return Ok(more);
        }
        let deferred: Vec<HierObjectId> = timing::repeat::deferred(tx, &state)
            .await?
            .iter()
            .map(|deferral| deferral.iteration.into())
            .collect();
        let (group, row_version) = state.group(&uid).ok_or(ExecutionError::Inconsistent)?;
        let item = item_of(&state, group)?;
        let records = records_of(&state, &group.plan_execution);
        let mut changed = false;
        let mut group_now = group.clone();
        if !lifecycle::outcome(&group.state)
            .map_err(ExecutorError::State)?
            .is_terminal()
            && let Some(aggregated) = item.aggregate(group, &records, &deferred)?
        {
            more.extend(close(tx, execution_id, &state, &aggregated.close, now, recording).await?);
            if let Some((group_moved, event)) = advance::group_moved(group, aggregated.state, now)?
            {
                timing::write(
                    tx,
                    execution_id,
                    &[],
                    &[(ItemExecution::from(group_moved.clone()), Some(row_version))],
                    vec![event],
                    recording,
                )
                .await?;
                if lifecycle::outcome(&group_moved.state)
                    .map_err(ExecutorError::State)?
                    .is_terminal()
                {
                    more.extend(
                        timing::repeat::iterate_group(
                            tx,
                            cdr,
                            execution_id,
                            &group_moved,
                            now,
                            recording,
                        )
                        .await?,
                    );
                }
                group_now = group_moved;
                changed = true;
            }
        }
        if state.work_plan.record.status == ExecutionStatus::Active
            && let Some(definition) = item.task_group()
            && let Some(member) = advance::next(definition, &group_now, &records, &deferred)?
        {
            more.extend(
                reach(
                    tx,
                    cdr,
                    execution_id,
                    &state,
                    Member {
                        item: member,
                        group: &group_now,
                    },
                    now,
                    recording,
                )
                .await?,
            );
            current = Some(uid);
            continue;
        }
        if !changed {
            return Ok(more);
        }
        if group_now.parent.is_none() {
            body_moved = true;
        }
        current = group_now.parent;
    }
    if body_moved {
        follow_body(tx, execution_id, moved.plan_execution, now, recording).await?;
    }
    Ok(more)
}

/// Whether the engine moves records of an execution in `status`: while it
/// is active or suspended ("Aggregate state", Suspending an execution).
fn running(status: &ExecutionStatus) -> bool {
    matches!(status, ExecutionStatus::Active | ExecutionStatus::Suspended)
}

/// The plan item a group execution runs, borrowed from the definition.
enum Item<'a> {
    /// The body of a task plan.
    Body(&'a TaskGroup),
    /// A member of the definition.
    Member(&'a PlanItem),
}

impl Item<'_> {
    fn task_group(&self) -> Option<&TaskGroup> {
        match self {
            Self::Body(group) => Some(group),
            Self::Member(PlanItem::TaskGroup(group)) => Some(group),
            Self::Member(_) => None,
        }
    }

    fn aggregate(
        &self,
        execution: &GroupExecution,
        records: &[&ItemExecution],
        deferred: &[HierObjectId],
    ) -> Result<Option<Aggregated>, AdvanceError> {
        match self {
            Self::Body(group) => {
                advance::aggregate_group(group, execution, records, deferred).map(Some)
            }
            Self::Member(item) => advance::aggregate(item, execution, records, deferred),
        }
    }
}

/// The plan item a group execution runs: a member of the definition, or
/// the body of its task plan.
fn item_of<'a>(state: &'a State, group: &GroupExecution) -> Result<Item<'a>, ExecutorError> {
    if group.parent.is_none() {
        let plan_id = state
            .plan_id(&group.plan_execution)
            .ok_or(ExecutionError::Inconsistent)?;
        return state
            .definition
            .plans
            .iter()
            .find(|plan| plan.id == plan_id)
            .map(|plan| Item::Body(&plan.body))
            .ok_or(ExecutorError::NotInDefinition);
    }
    phase::plan_item(&state.definition, &group.item_id)
        .map(Item::Member)
        .ok_or(ExecutorError::NotInDefinition)
}

fn records_of<'a>(state: &'a State, plan_execution: &HierObjectId) -> Vec<&'a ItemExecution> {
    state
        .items
        .iter()
        .map(|stored| &stored.record)
        .filter(|record| match record {
            ItemExecution::TaskExecution(task) => &task.plan_execution == plan_execution,
            ItemExecution::GroupExecution(group) => &group.plan_execution == plan_execution,
        })
        .collect()
}

/// Ends the open member executions `close` a join closed: each open task
/// in them through [`advance::close`], and each open group among them
/// `cancelled` by its aggregate move. Returns the tasks it moved.
pub(crate) async fn close(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    state: &State,
    close: &[HierObjectId],
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    if close.is_empty() {
        return Ok(Vec::new());
    }
    let mut scope: Vec<OpenTask<'_>> = Vec::new();
    for (task, _) in state.tasks() {
        let closed = close
            .iter()
            .any(|uid| &task.uid == uid || state.within(task, uid));
        if closed && !ended(&task.state)? {
            scope.push(state.open_task(task)?);
        }
    }
    let mut mint = minter()?;
    let closed = advance::close(&scope, &state.work_plan.record.uid, now, &mut mint)?;
    let mut items: Vec<(ItemExecution, Option<i64>)> = closed
        .tasks
        .iter()
        .map(|task| {
            let row_version = state.task(&task.uid).map(|(_, row_version)| row_version);
            (ItemExecution::from(task.clone()), row_version)
        })
        .collect();
    let mut events = closed.events;
    for (group, row_version) in state.groups() {
        if close.contains(&group.uid)
            && !ended(&group.state)?
            && let Some((cancelled, event)) =
                advance::group_moved(group, TaskState::Cancelled, now)?
        {
            items.push((ItemExecution::from(cancelled), Some(row_version)));
            events.push(event);
        }
    }
    if events.is_empty() {
        return Ok(Vec::new());
    }
    timing::write(tx, execution_id, &[], &items, events, recording).await?;
    timing::insert_holds(tx, execution_id, &closed.holds).await?;
    Ok(closed.tasks)
}

fn ended(state: &TaskState) -> Result<bool, ExecutorError> {
    Ok(lifecycle::outcome(state)
        .map_err(ExecutorError::State)?
        .is_terminal())
}

/// The next member a sequential group reaches.
#[derive(Clone, Copy)]
struct Member<'a> {
    /// The member's plan item.
    item: &'a PlanItem,
    /// The group execution it is reached in.
    group: &'a GroupExecution,
}

/// Reaches `member` with its timers, resolving its focus and parallel
/// instances through `cdr`, and enables each task it reaches that nothing
/// gates. Returns the enabled tasks and those the reach failed.
/// Reaches `item`, a member or the chosen branch body of `group`, as a
/// sequential group reaches its next member, and returns the tasks it
/// enabled.
///
/// # Errors
///
/// As the reach of a group's next member.
pub(crate) async fn reach_member<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    item: &PlanItem,
    group: &GroupExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let state = tx.state(execution_id, recording.keys()).await?;
    reach(
        tx,
        cdr,
        execution_id,
        &state,
        Member { item, group },
        now,
        recording,
    )
    .await
}

async fn reach<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    state: &State,
    member: Member<'_>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let Member {
        item: member,
        group,
    } = member;
    let caller = timing::service(recording)?;
    let at = Header::new(now, ferrotask_engine::history::Attribution::system())
        .time()
        .clone();
    let act = Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let mut mint = minter()?;
    let mut reached = phase::reach(
        member,
        &state.task_definitions,
        Place {
            plan_execution: &group.plan_execution,
            parent: Some(&group.uid),
        },
        &act,
        &mut mint,
    );
    let bound = timing::resolve(
        tx,
        cdr,
        state,
        &mut reached,
        Resolving {
            execution_id,
            act: &act,
            now,
            recording,
        },
        &mut mint,
    )
    .await?;
    let mut ended_tasks = timing::ended_on_reach(&reached)?;
    let mut events = std::mem::take(&mut reached.events);
    let armed = arm::stamp(
        &mut reached,
        &mut events,
        arm::Plans {
            known: &state.plan_records(),
            started: &[],
        },
        &state.definition,
        now.timestamp(),
        state.timeline()?,
        &Booked::read(tx, execution_id, &state.definition, recording.subject).await?,
    )?;
    let items: Vec<ItemExecution> = reached
        .groups
        .iter()
        .cloned()
        .map(ItemExecution::from)
        .chain(reached.tasks.iter().cloned().map(ItemExecution::from))
        .collect();
    timing::create(tx, execution_id, &items, &bound, events, recording).await?;
    let key = recording.subject;
    arm_reach(tx, execution_id, &state.definition, &armed, &items, key).await?;
    let uids: Vec<HierObjectId> = reached.tasks.iter().map(|task| task.uid.clone()).collect();
    let mut moved = enable_reached(tx, execution_id, &uids, now, recording).await?;
    moved.append(&mut ended_tasks);
    Ok(moved)
}

/// Enables each of the just reached tasks `uids` whose item has no `start`
/// and which has no `earliest_start`, in the transaction that reached it
/// ("Availability"), unless the execution is suspended. Returns the tasks
/// it enabled, for the caller to run [`crate::executor::task::after_move`] on.
///
/// # Errors
///
/// Returns an [`ExecutorError`] for a move the engine refuses or a read or
/// write that fails.
pub(crate) async fn enable_reached(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    uids: &[HierObjectId],
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    if uids.is_empty() {
        return Ok(Vec::new());
    }
    let state = tx.state(execution_id, recording.keys()).await?;
    // NOTE: PROC 2.0.0 draft, "Aggregate state", Suspending an execution: while the execution is
    // suspended the engine enables nothing.
    if state.work_plan.record.status != ExecutionStatus::Active {
        return Ok(Vec::new());
    }
    let mut enabled = Vec::new();
    let mut items = Vec::new();
    let mut events: Vec<Pending> = Vec::new();
    for uid in uids {
        let Some((task, row_version)) = state.task(uid) else {
            continue;
        };
        let item = phase::plan_item(&state.definition, &task.item_id)
            .ok_or(ExecutorError::NotInDefinition)?;
        if let Some((task, event)) = advance::enable(task, item, state.facts(task)?, now)? {
            items.push((ItemExecution::from(task.clone()), Some(row_version)));
            events.push(event);
            enabled.push(task);
        }
    }
    if !events.is_empty() {
        timing::write(tx, execution_id, &[], &items, events, recording).await?;
    }
    Ok(enabled)
}

/// Moves the task plan execution `plan_execution` with its body group, and
/// ends the work plan execution once its top-level plans have ended
/// ("Aggregate state", Task plan and Work plan execution; "Phases",
/// Termination).
async fn follow_body(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    plan_execution: &HierObjectId,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let state = tx.state(execution_id, recording.keys()).await?;
    let stored = state
        .plans
        .iter()
        .find(|plan| &plan.record.uid == plan_execution)
        .ok_or(ExecutionError::Inconsistent)?;
    if !running(&stored.record.status) {
        return Ok(());
    }
    let Some((body, _)) = state
        .groups()
        .find(|(group, _)| &group.plan_execution == plan_execution && group.parent.is_none())
    else {
        return Ok(());
    };
    let Some((plan, event)) = advance::plan_moved(&stored.record, &body.state, now)? else {
        return Ok(());
    };
    timing::write(
        tx,
        execution_id,
        &[(plan.clone(), stored.row_version)],
        &[],
        vec![event],
        recording,
    )
    .await?;
    if running(&plan.status) {
        return Ok(());
    }
    let plans: Vec<_> = state
        .plans
        .iter()
        .map(|stored| {
            if stored.record.uid == plan.uid {
                plan.clone()
            } else {
                stored.record.clone()
            }
        })
        .collect();
    let Some(status) =
        phase::termination::terminal_status(&state.work_plan.record, &plans, hand_offs(&state)?)
    else {
        return Ok(());
    };
    let at = Header::new(now, ferrotask_engine::history::Attribution::system())
        .time()
        .clone();
    let (ended, event) = phase::termination::terminate(&state.work_plan.record, status, &at)?;
    tx.write(
        execution_id,
        &Change {
            work_plan: Some((&ended, state.work_plan.row_version)),
            ..Change::default()
        },
        vec![event],
        recording,
    )
    .await?;
    Ok(())
}

/// Whether a hand-off the execution started is still open.
fn hand_offs(state: &State) -> Result<HandOffs, ExecutorError> {
    for (task, _) in state.tasks() {
        if matches!(
            phase::plan_item(&state.definition, &task.item_id),
            Some(PlanItem::HandOffTask(_))
        ) && !ended(&task.state)?
        {
            return Ok(HandOffs::Open);
        }
    }
    Ok(HandOffs::Closed)
}
