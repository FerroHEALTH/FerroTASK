// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task operation `transition` and the steps every task move runs.
//!
//! PROC 2.0.0 draft, "Task operations", through
//! [`ferrotask_engine::perform`] (`docs/architecture.md` section 8.2): the
//! reads a transition takes, the move in one transaction, and the timing,
//! group and scope steps after it.

use super::{ExecutorError, instant};
use std::sync::Arc;

use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::execution::Act;
use ferrotask_engine::lifecycle::{self};
use ferrotask_engine::moves::Stamp;
use ferrotask_engine::moves::hold as engine_hold;
use ferrotask_engine::patient;
use ferrotask_engine::perform::{self, Rights};
use ferrotask_engine::phase::Place;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::execution::head::item_head;
use crate::execution::{self, Change, ExecutionError, Stored, Write};
use crate::history::{self, Head};
use crate::moves::{self as store_moves};
use crate::seal::SubjectKey;
use crate::transition::{Applied, Recording};
use crate::unit::{State, Unit};

/// A task execution as a `transition` reads it: its work plan execution,
/// its row version and the EHR its entries belong to.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskRead {
    /// The work plan execution's id.
    pub execution_id: Uuid,
    /// The work plan execution.
    pub work_plan: WorkPlanExecution,
    /// The task execution.
    pub task: TaskExecution,
    /// Its row version.
    pub row_version: i64,
    /// The EHR every entry it commits belongs to
    /// ([`ferrotask_engine::patient::home`]); `None` for a task of a group
    /// subject with no patient focus.
    pub home: Option<HierObjectId>,
}

/// Reads the task execution `task` with what a `transition` needs to place
/// and commit its entries.
///
/// # Errors
///
/// Returns [`ExecutorError::NotATask`] for an item execution that is no
/// task, and [`ExecutorError::Execution`] when it does not exist or a read
/// fails.
pub async fn read_task(
    pool: &PgPool,
    task: Uuid,
    key: Option<&SubjectKey>,
) -> Result<TaskRead, ExecutorError> {
    let mut tx = pool.begin().await?;
    let stored = execution::item(&mut tx, task, key).await?;
    let ItemExecution::TaskExecution(record) = stored.record else {
        return Err(ExecutorError::NotATask);
    };
    let work_plan = execution::work_plan(&mut tx, stored.execution_id, key).await?;
    let groups = groups_of(&mut tx, stored.execution_id, key).await?;
    tx.commit().await?;
    let home = patient::home(&work_plan.record, &record, &groups).cloned();
    Ok(TaskRead {
        execution_id: stored.execution_id,
        work_plan: work_plan.record,
        task: *record,
        row_version: stored.row_version,
        home,
    })
}

/// Reads the task execution `task` alone, as a write's answer carries it:
/// one statement, with no read of its execution or groups.
///
/// # Errors
///
/// As [`read_task`].
pub async fn stored_task(
    pool: &PgPool,
    task: Uuid,
    key: Option<&SubjectKey>,
) -> Result<Stored<TaskExecution>, ExecutorError> {
    let mut conn = pool.acquire().await?;
    let stored = execution::item(&mut conn, task, key).await?;
    let ItemExecution::TaskExecution(record) = stored.record else {
        return Err(ExecutorError::NotATask);
    };
    Ok(Stored {
        execution_id: stored.execution_id,
        record: *record,
        row_version: stored.row_version,
    })
}

/// What a caller's `transition` reads once, before its transaction: the
/// task as [`read_task`] answers it, with the state of its execution that
/// the transaction's unit starts from ([`transition_from`]).
#[derive(Clone)]
pub struct TransitionRead {
    /// The task, its execution and its patient's EHR.
    pub task: TaskRead,
    pub(crate) state: Arc<State>,
    pub(crate) key_id: Option<Uuid>,
}

impl std::fmt::Debug for TransitionRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransitionRead")
            .field("execution_id", &self.task.execution_id)
            .finish_non_exhaustive()
    }
}

impl TransitionRead {
    /// The definition the execution runs.
    #[must_use]
    pub fn definition(&self) -> &Arc<WorkPlan> {
        &self.state.definition
    }

    /// The task definitions its tasks refine.
    #[must_use]
    pub fn task_definitions(&self) -> &[TaskDefinition] {
        &self.state.task_definitions
    }
}

/// Reads the task execution `task` and the whole state of its execution
/// once, opening sealed records under `recording`'s keys, for a
/// `transition` whose unit starts from it.
///
/// # Errors
///
/// As [`read_task`].
pub async fn read_for_transition(
    pool: &PgPool,
    task: Uuid,
    recording: Recording<'_>,
) -> Result<TransitionRead, ExecutorError> {
    let mut conn = pool.acquire().await?;
    let execution_id: Option<Uuid> =
        sqlx::query_scalar("SELECT execution_id FROM item_execution WHERE item_execution_id = $1")
            .bind(task)
            .fetch_optional(&mut *conn)
            .await?;
    let execution_id = execution_id.ok_or(ExecutionError::Unknown)?;
    let state = State::read(&mut conn, execution_id, recording.keys()).await?;
    let wanted = task.to_string();
    let stored = state
        .items
        .iter()
        .find(|stored| item_head(&stored.record).uid.value() == wanted)
        .ok_or(ExecutionError::Unknown)?;
    let ItemExecution::TaskExecution(record) = &stored.record else {
        return Err(ExecutorError::NotATask);
    };
    let groups: Vec<GroupExecution> = state.groups().map(|(group, _)| group.clone()).collect();
    let home = patient::home(&state.work_plan.record, record, &groups).cloned();
    let read = TaskRead {
        execution_id,
        work_plan: state.work_plan.record.clone(),
        task: (**record).clone(),
        row_version: stored.row_version,
        home,
    };
    Ok(TransitionRead {
        task: read,
        key_id: recording.subject.map(SubjectKey::key_id),
        state: Arc::new(state),
    })
}

/// Applies a caller's `transition` in one transaction whose unit starts
/// from `read`, the state the caller read once ([`read_for_transition`]),
/// so the task and its execution are not read again.
///
/// # Errors
///
/// As [`transition`].
pub async fn transition_from<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    read: &TransitionRead,
    transitioning: Transitioning<'_>,
    recording: Recording<'_>,
) -> Result<Applied, ExecutorError> {
    let mut tx = pool.begin().await?;
    let applied = transition_in(
        &mut Unit::from_read(&mut tx, read),
        cdr,
        transitioning,
        recording,
    )
    .await?;
    tx.commit().await?;
    Ok(applied)
}

/// The group executions of `execution_id`.
async fn groups_of(
    tx: &mut PgConnection,
    execution_id: Uuid,
    key: Option<&SubjectKey>,
) -> Result<Vec<GroupExecution>, ExecutorError> {
    Ok(execution::groups(tx, execution_id, key)
        .await?
        .into_iter()
        .filter_map(|stored| match stored.record {
            ItemExecution::GroupExecution(group) => Some(*group),
            ItemExecution::TaskExecution(_) => None,
        })
        .collect())
}

/// A `transition` of one task execution by its caller (PROC 2.0.0 draft,
/// "Task operations").
#[derive(Debug, Clone)]
pub struct Transitioning<'a> {
    /// The task execution.
    pub task: Uuid,
    /// The row version the caller read it at (`If-Match`).
    pub expected: i64,
    /// The verb.
    pub verb: &'a TaskTransition,
    /// The definition the execution runs.
    pub definition: &'a WorkPlan,
    /// The task definitions its tasks refine by `definition_ref`.
    pub task_definitions: &'a [TaskDefinition],
    /// The entries committed with the move, each placed in the task's
    /// patient's EHR by [`ferrotask_engine::patient::place`].
    pub entries: Vec<LocatableRef>,
    /// The caller's rights on the task.
    pub rights: Rights,
    /// The caller's comment.
    pub comment: Option<String>,
    /// Who moves it, when and with what coded reason.
    pub act: Act<'a>,
}

/// Applies a caller's `transition` to a task execution in one transaction.
///
/// The task as it becomes and its `TASK_TRANSITION_EVENT` are stored under
/// the row version the caller read (`docs/architecture.md` section 8.2).
/// A move that ends a task with an open `HOLD` releases the hold in the
/// same transaction, and its outcome is not applied (PROC 2.0.0 draft,
/// `HOLD`: "The performer ends the task first, by any transition"). A halt
/// holds no performer's move (section 25.10). The engine's moves after it
/// run in the same transaction, and a reach they make resolves its focus
/// and parallel instances through `cdr`, the port acting for FerroTASK's
/// service identity (section 9.4).
///
/// # Errors
///
/// Returns [`ExecutorError::Conflict`] when the row version is not
/// `expected` or a concurrent change commits first,
/// [`ExecutorError::NotATask`] for an item execution that is no task,
/// [`ExecutorError::NotInDefinition`] for a task whose item the definition
/// does not hold, [`ExecutorError::Transition`] for a move the draft
/// refuses, [`ExecutorError::Reach`] for a focus or parallel instances of
/// a reach after the move that `cdr` cannot resolve, and another
/// [`ExecutorError`] when a read or write fails; nothing is then stored.
pub async fn transition<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    transitioning: Transitioning<'_>,
    recording: Recording<'_>,
) -> Result<Applied, ExecutorError> {
    let mut tx = pool.begin().await?;
    let applied = transition_in(&mut Unit::new(&mut tx), cdr, transitioning, recording).await?;
    tx.commit().await?;
    Ok(applied)
}

/// Runs [`transition`] inside the caller's transaction `tx`, which the
/// caller commits; it begins and commits nothing.
///
/// # Errors
///
/// As [`transition`]; the caller rolls `tx` back on an error.
pub async fn transition_in<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    transitioning: Transitioning<'_>,
    recording: Recording<'_>,
) -> Result<Applied, ExecutorError> {
    let expected = transitioning.expected;
    let stored = match tx.kept_item(transitioning.task) {
        Some(kept) => kept,
        None => Arc::new(execution::item(tx, transitioning.task, recording.keys()).await?),
    };
    if stored.row_version != expected {
        return Err(ExecutorError::Conflict { expected });
    }
    let ItemExecution::TaskExecution(task) = &stored.record else {
        return Err(ExecutorError::NotATask);
    };
    let work = perform::work_of(
        transitioning.definition,
        transitioning.task_definitions,
        &task.item_id,
    )
    .ok_or(ExecutorError::NotInDefinition)?;
    let now = instant(transitioning.act.at)?;
    let moved = perform::transition(&perform::Transition {
        task,
        work: &work,
        verb: transitioning.verb,
        entries: transitioning.entries,
        rights: transitioning.rights,
        act: transitioning.act,
        comment: transitioning.comment,
        now: &now,
    })?;
    let moved_task = moved.task.clone();
    let record = ItemExecution::from(moved.task);
    let head = match tx
        .write(
            stored.execution_id,
            &Change {
                items: vec![Write::Changed {
                    record: &record,
                    row_version: expected,
                }],
                ..Change::default()
            },
            vec![moved.event],
            recording,
        )
        .await
    {
        Ok(head) => head,
        Err(ExecutorError::Execution(ExecutionError::Conflict)) => {
            return Err(ExecutorError::Conflict { expected });
        }
        Err(error) => return Err(error),
    };
    let last = after_move(
        tx,
        cdr,
        &Moved {
            execution_id: stored.execution_id,
            task: &moved_task,
            now: &now,
        },
        recording,
    )
    .await?
    .unwrap_or(head);
    Ok(Applied {
        row_version: expected.saturating_add(1),
        head: last,
        event: head.seq,
    })
}

/// A task execution as one move left it, written in the caller's
/// transaction.
#[derive(Debug, Clone, Copy)]
pub struct Moved<'a> {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The task as the move left it.
    pub task: &'a TaskExecution,
    /// The move's instant.
    pub now: &'a jiff::ZonedDateTime,
}

/// The step every task move runs after its write, a performer's and the
/// engine's alike, in the move's transaction, and returns the history head
/// its events made, if any.
///
/// A move that ends the task releases its open `HOLD` (PROC 2.0.0 draft,
/// `HOLD`). A reach the step makes resolves its focus and parallel
/// instances through `cdr`, the port acting for FerroTASK's service
/// identity; the CDR is asked inside the move's transaction, so the move
/// and what it reaches commit together or not at all.
///
/// # Errors
///
/// Returns [`ExecutorError::Reach`] for a focus or parallel instances
/// `cdr` cannot resolve, and another [`ExecutorError`] when a read or
/// write fails.
pub async fn after_move<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    moved: &Moved<'_>,
    recording: Recording<'_>,
) -> Result<Option<Head>, ExecutorError> {
    let mut head = None;
    let mut queue = vec![moved.task.clone()];
    let mut steps = 0_usize;
    while let Some(task) = queue.pop() {
        steps = steps.saturating_add(1);
        if steps > MOVES_PER_STEP {
            return Err(ExecutorError::Unsettled);
        }
        let ended = lifecycle::outcome(&task.state)
            .map_err(ExecutorError::State)?
            .is_terminal();
        if ended
            && let Some(released) =
                release_hold(tx, moved.execution_id, &task, moved.now, recording).await?
        {
            head = Some(released);
        }
        if task.state == TaskState::EnteredInError {
            Box::pin(crate::recreate::recreate_in_error(
                tx,
                moved.execution_id,
                &task,
                moved.now,
                recording,
            ))
            .await?;
        }
        queue.extend(
            crate::timing::after(tx, cdr, moved.execution_id, &task, moved.now, recording).await?,
        );
        queue.extend(
            crate::advance::after(
                tx,
                cdr,
                moved.execution_id,
                Place {
                    plan_execution: &task.plan_execution,
                    parent: task.parent.as_ref(),
                },
                moved.now,
                recording,
            )
            .await?,
        );
        queue.extend(
            Box::pin(crate::choice::settle_open(
                tx,
                cdr,
                moved.execution_id,
                moved.now,
                recording,
            ))
            .await?,
        );
    }
    Ok(history::last(tx, moved.execution_id)
        .await
        .map_err(ExecutionError::from)?
        .or(head))
}

/// The most task moves one step may lead to before it is refused as one
/// that does not come to rest.
const MOVES_PER_STEP: usize = 4096;

/// Runs [`after_move`] for each of `moved`, the tasks an engine step moved
/// in `tx`, and returns how many tasks moved in all.
///
/// # Errors
///
/// As [`after_move`].
pub(crate) async fn after_moves<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    moved: Vec<TaskExecution>,
    now: &jiff::ZonedDateTime,
    recording: Recording<'_>,
) -> Result<usize, ExecutorError> {
    let count = moved.len();
    for task in &moved {
        after_move(
            tx,
            cdr,
            &Moved {
                execution_id,
                task,
                now,
            },
            recording,
        )
        .await?;
    }
    Ok(count)
}

/// Releases the open hold on `task`, if any, with its `hold_released`
/// event, and returns the history head that event made.
pub(crate) async fn release_hold(
    tx: &mut PgConnection,
    execution_id: Uuid,
    task: &TaskExecution,
    now: &jiff::ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Option<Head>, ExecutorError> {
    let hold_id: Option<String> = sqlx::query_scalar(
        "SELECT hold_id FROM hold WHERE execution_id = $1 AND task_execution = $2 \
         AND hold_state = 'open' FOR UPDATE",
    )
    .bind(execution_id)
    .bind(task.uid.value())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(hold_id) = hold_id else {
        return Ok(None);
    };
    let hold = store_moves::hold(tx, &hold_id)
        .await
        .map_err(|error| ExecutorError::Hold(Box::new(error)))?
        .ok_or(ExecutionError::Inconsistent)?;
    let released = engine_hold::release(&hold.record, Stamp { sequence: 0, now })
        .map_err(|_refused| ExecutionError::Inconsistent)?;
    let head = store_moves::end_hold(
        tx,
        &released.hold,
        hold.row_version,
        recording,
        vec![released.event],
    )
    .await
    .map_err(|error| ExecutorError::Hold(Box::new(error)))?;
    Ok(Some(head))
}
