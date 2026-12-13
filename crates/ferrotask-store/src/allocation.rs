// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Allocation through the store, with the lapse of an inactive claim
//! (PROC 2.0.0 draft, "Worklist operations", rule W2;
//! `docs/architecture.md` section 7.7).
//!
//! [`apply`] reads the task execution, lets the caller choose the
//! operation from the task and its `PERFORMER_SPEC`, checks it through
//! [`ferrotask_engine::allocation::allocate`] and writes the owner, and the
//! state for the release of a started task, with the `ALLOCATION_EVENT`
//! (and that release's `TASK_TRANSITION_EVENT`) in one transaction under
//! the row version the caller read. Every allocation disarms the lapse
//! timer of the task's previous claim, and a `claim` arms a new one in the
//! task's scope, due once the deployment's claim time has passed. When it
//! fires, the lapse clears the owner of a task still `available`
//! with an owner, recorded as `released` with `source` `system`. The lapse
//! and its timer are FerroTASK's own design: the draft leaves the
//! inactivity rule to the deployment.

use ferrotask_engine::allocation::{self, Caller, Operation, Refusal, Target};
use ferrotask_engine::history::{
    self, Attribution, Header, ItemExecution as HistoryItem, Move, Pending,
};
use ferrotask_engine::lifecycle::{Cause, Item};
use ferrotask_engine::{perform, phase, worklist};
use jiff::{SignedDuration, ZonedDateTime};
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Write};
use crate::executor::ExecutorError;
use crate::history::Head;
use crate::scope::{self, ScopeKind};
use crate::timer::{self, DueTimer, NewTimer};
use crate::timing::Fired;
use crate::transition::Recording;
use crate::unit::{State, Unit};

/// The `kind` of the timer that lapses a claim.
pub const LAPSE_KIND: &str = "claim_lapse";

/// An allocation that was not applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AllocationError {
    /// The item execution does not exist.
    #[error("the item execution does not exist")]
    NotFound,
    /// The item execution is a group.
    #[error("only a task execution is allocated")]
    NotATask,
    /// The row version is not the one the caller read.
    #[error("the task execution changed under the allocation")]
    Conflict {
        /// The row version the caller expected.
        expected: i64,
    },
    /// The draft refused the operation.
    #[error("the allocation was refused")]
    Refused(#[source] Refusal),
    /// The change could not be read, recorded or armed.
    #[error("the allocation was not stored")]
    Executor(#[source] Box<ExecutorError>),
    /// A statement failed.
    #[error("an allocation statement failed")]
    Store(#[source] sqlx::Error),
}

impl From<ExecutorError> for AllocationError {
    fn from(error: ExecutorError) -> Self {
        Self::Executor(Box::new(error))
    }
}

/// What one allocation is made with.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// Who allocates.
    pub caller: &'a Caller,
    /// The instant of the act, the database clock's.
    pub now: &'a ZonedDateTime,
    /// How long a claim stays with its owner while the task is not
    /// started; `None` keeps every claim.
    pub lapse_after: Option<SignedDuration>,
}

/// An allocation that committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allocated {
    /// The task execution row's new version.
    pub row_version: i64,
    /// The history head the last event made.
    pub head: Head,
    /// The sequence of its `ALLOCATION_EVENT`.
    pub event: i64,
}

/// Applies the allocation `choose` returns for the task execution `item`
/// read at row version `expected`, its `PERFORMER_SPEC` given beside it.
///
/// # Errors
///
/// Returns [`AllocationError::NotFound`] for no such item execution,
/// [`AllocationError::NotATask`] for a group, [`AllocationError::Conflict`]
/// when the row version is not `expected` or a concurrent change commits
/// first, [`AllocationError::Refused`] with the draft's refusal, and
/// [`AllocationError::Executor`] or [`AllocationError::Store`] when a read or
/// write fails. Nothing is stored unless the allocation commits.
pub async fn apply<F>(
    pool: &sqlx::PgPool,
    item: Uuid,
    expected: i64,
    recording: Recording<'_>,
    request: Request<'_>,
    choose: F,
) -> Result<Allocated, AllocationError>
where
    F: FnOnce(&TaskExecution, Option<&PerformerSpec>) -> Operation,
{
    let mut tx = pool.begin().await.map_err(AllocationError::Store)?;
    let allocated = apply_in(
        &mut Unit::new(&mut tx),
        item,
        expected,
        recording,
        request,
        choose,
    )
    .await?;
    tx.commit().await.map_err(AllocationError::Store)?;
    Ok(allocated)
}

/// Runs [`apply`] inside the caller's transaction `tx`, which the caller
/// commits; it begins and commits nothing.
///
/// # Errors
///
/// As [`apply`]; the caller rolls `tx` back on an error.
pub async fn apply_in<F>(
    tx: &mut Unit<'_>,
    item: Uuid,
    expected: i64,
    recording: Recording<'_>,
    request: Request<'_>,
    choose: F,
) -> Result<Allocated, AllocationError>
where
    F: FnOnce(&TaskExecution, Option<&PerformerSpec>) -> Operation,
{
    let execution_id: Option<Uuid> =
        sqlx::query_scalar("SELECT execution_id FROM item_execution WHERE item_execution_id = $1")
            .bind(item)
            .fetch_optional(&mut **tx)
            .await
            .map_err(AllocationError::Store)?;
    let execution_id = execution_id.ok_or(AllocationError::NotFound)?;
    let state = tx.state(execution_id, recording.subject).await?;
    let (task, row_version) = state
        .tasks()
        .find(|(task, _)| execution::uuid(&task.uid).is_ok_and(|uid| uid == item))
        .map(|(task, row_version)| (task.clone(), row_version))
        .ok_or(AllocationError::NotATask)?;
    if row_version != expected {
        return Err(AllocationError::Conflict { expected });
    }
    let facts = state.facts(&task)?;
    let performer = performer(&state, &task);
    let operation = choose(&task, performer);
    let made = allocation::allocate(
        request.caller,
        Target {
            item: Item::Task(facts),
            state: &task.state,
            owner: task.owner.as_deref(),
        },
        operation.clone(),
    )
    .map_err(AllocationError::Refused)?;
    let attribution = attribution(request.caller)?;
    let header = Header::new(request.now, attribution.clone());
    let event = made.event(task.uid.clone(), 0, header.time().clone());
    let mut events = vec![Pending::new(ExecutionEvent::from(event)).map_err(ExecutorError::from)?];
    let mut changed = task.clone();
    if let Some(to) = made.moved() {
        let (moved, pending) = history::transition(
            &HistoryItem {
                uid: task.uid.clone(),
                item_id: task.item_id.clone(),
                execution_number: task.execution_number,
            },
            &Move {
                item: Item::Task(facts),
                from: &task.state,
                verb: &TaskTransition::Release,
                cause: &Cause::Performer,
            },
            Header::new(request.now, attribution),
            Vec::new(),
            None,
        )
        .map_err(ExecutorError::from)?;
        if moved != *to {
            return Err(ExecutorError::from(ExecutionError::Inconsistent).into());
        }
        events.push(pending);
        changed.state = to.clone();
    }
    changed.owner = made.owner().cloned().map(Box::new);
    let record = ItemExecution::from(changed);
    let change = Change {
        items: vec![Write::Changed {
            record: &record,
            row_version: expected,
        }],
        ..Change::default()
    };
    let back = i64::try_from(events.len().saturating_sub(1)).unwrap_or(i64::MAX);
    let head = match tx.write(execution_id, &change, events, recording).await {
        Ok(head) => head,
        Err(ExecutorError::Execution(ExecutionError::Conflict)) => {
            return Err(AllocationError::Conflict { expected });
        }
        Err(error) => return Err(error.into()),
    };
    let row_version = expected.saturating_add(1);
    disarm_lapse(tx, item).await?;
    if let (Operation::Claim(_), Some(after)) = (&operation, request.lapse_after) {
        arm_lapse(tx, execution_id, item, row_version, request.now, after).await?;
    }
    Ok(Allocated {
        row_version,
        head,
        event: head.seq.saturating_sub(back),
    })
}

/// The `PERFORMER_SPEC` of `task` (the draft's refinement rule).
fn performer<'a>(state: &'a State, task: &TaskExecution) -> Option<&'a PerformerSpec> {
    let item = phase::plan_item(&state.definition, &task.item_id)?;
    worklist::performer(item, perform::refined(item, &state.task_definitions))
}

/// The attribution of the events `caller` records.
fn attribution(caller: &Caller) -> Result<Attribution, ExecutorError> {
    Ok(match caller {
        Caller::Person { party, .. } => {
            Attribution::new(EventSource::Performer, Some(party.clone()))?
        }
        Caller::Service { party, .. } => {
            Attribution::new(EventSource::Service, Some(party.clone()))?
        }
        Caller::Engine => Attribution::system(),
    })
}

/// The live scope of the task execution `item`.
async fn task_scope(
    tx: &mut PgConnection,
    execution_id: Uuid,
    item: Uuid,
) -> Result<Option<scope::ScopeId>, ExecutorError> {
    Ok(scope::scopes(tx, execution_id)
        .await?
        .into_iter()
        .find(|row| {
            row.record == item && row.kind == ScopeKind::TaskExecution && row.left_at_seq.is_none()
        })
        .map(|row| row.id))
}

/// The idempotency key prefix of the lapse timers of the task execution
/// `item`.
fn lapse_prefix(item: Uuid) -> String {
    format!("{LAPSE_KIND}/{item}/")
}

/// Disarms the lapse timer of the task execution `item` that has neither
/// fired nor been claimed.
async fn disarm_lapse(tx: &mut PgConnection, item: Uuid) -> Result<(), AllocationError> {
    sqlx::query(
        "UPDATE timer SET disarmed_at = clock_timestamp() \
         WHERE kind = $1 AND starts_with(idempotency_key, $2) \
         AND fired_at IS NULL AND claimed_at IS NULL AND disarmed_at IS NULL",
    )
    .bind(LAPSE_KIND)
    .bind(lapse_prefix(item))
    .execute(&mut *tx)
    .await
    .map_err(AllocationError::Store)?;
    Ok(())
}

/// Arms the lapse timer of the claim that made the task execution `item`
/// row version `row_version`, due `after` past `now`.
async fn arm_lapse(
    tx: &mut PgConnection,
    execution_id: Uuid,
    item: Uuid,
    row_version: i64,
    now: &ZonedDateTime,
    after: SignedDuration,
) -> Result<(), AllocationError> {
    let scope = task_scope(tx, execution_id, item)
        .await?
        .ok_or_else(|| AllocationError::from(ExecutorError::from(ExecutionError::Inconsistent)))?;
    let due_at = now
        .timestamp()
        .checked_add(after)
        .map_err(|error| AllocationError::from(ExecutorError::Instant(error)))?;
    let key = format!("{}{row_version}", lapse_prefix(item));
    timer::arm(
        tx,
        &NewTimer {
            execution_id,
            scope,
            kind: LAPSE_KIND,
            due_at,
            rule: None,
            idempotency_key: &key,
        },
    )
    .await
    .map_err(|error| AllocationError::from(ExecutorError::from(error)))?;
    Ok(())
}

/// Applies the lapse timer `due`, claimed in `tx`, at `now`: the task
/// execution its scope belongs to loses its owner when it is still
/// `available` with one, recorded as `released` with `source` `system`; a
/// task started or released since moves nothing.
///
/// # Errors
///
/// Returns [`ExecutorError::Execution`] when the timer's scope names no
/// task execution of the execution, and another [`ExecutorError`] when a
/// read, the lapse or a write fails; the caller rolls `tx` back.
pub(crate) async fn lapse_fired(
    tx: &mut Unit<'_>,
    due: &DueTimer,
    recording: Recording<'_>,
    now: &ZonedDateTime,
) -> Result<Fired, ExecutorError> {
    let execution_id = due.execution_id;
    let record = scope::scopes(tx, execution_id)
        .await?
        .into_iter()
        .find(|row| row.id == due.scope && row.kind == ScopeKind::TaskExecution)
        .map(|row| row.record)
        .ok_or(ExecutionError::Inconsistent)?;
    let state = tx.state(execution_id, recording.subject).await?;
    let (task, row_version) = state
        .tasks()
        .find(|(task, _)| execution::uuid(&task.uid).is_ok_and(|uid| uid == record))
        .map(|(task, row_version)| (task.clone(), row_version))
        .ok_or(ExecutionError::Inconsistent)?;
    let mut fired = Fired {
        item_id: task.item_id.clone(),
        slot: LAPSE_KIND.to_owned(),
        moved: 0,
        notify: None,
    };
    if task.state != TaskState::Available || task.owner.is_none() {
        return Ok(fired);
    }
    let made = allocation::allocate(
        &Caller::Engine,
        Target {
            item: Item::Task(state.facts(&task)?),
            state: &task.state,
            owner: task.owner.as_deref(),
        },
        Operation::Lapse,
    )
    .map_err(|_refused| ExecutionError::Inconsistent)?;
    let header = Header::new(now, Attribution::system());
    let event = made.event(task.uid.clone(), 0, header.time().clone());
    let mut changed = task;
    changed.owner = None;
    let record = ItemExecution::from(changed);
    let change = Change {
        items: vec![Write::Changed {
            record: &record,
            row_version,
        }],
        ..Change::default()
    };
    tx.write(
        execution_id,
        &change,
        vec![Pending::new(ExecutionEvent::from(event))?],
        recording,
    )
    .await?;
    fired.moved = 1;
    Ok(fired)
}

/// The live lapse timers of `execution_id` whose task is one of `owned`,
/// the task executions still `available` with an owner, kept by a
/// recovery's rearm as their claim armed them: each row's scope, kind, due
/// instant and key.
///
/// # Errors
///
/// Returns [`ExecutorError::Store`] when the read fails and
/// [`ExecutorError::Instant`] for a due instant out of range.
pub(crate) async fn live_lapses(
    tx: &mut PgConnection,
    execution_id: Uuid,
    owned: &[Uuid],
) -> Result<Vec<(scope::ScopeId, String, jiff::Timestamp, String)>, ExecutorError> {
    if owned.is_empty() {
        return Ok(Vec::new());
    }
    let prefixes: Vec<String> = owned.iter().map(|item| lapse_prefix(*item)).collect();
    let rows: Vec<(Uuid, i64, String)> = sqlx::query_as(
        "SELECT scope_id, (extract(epoch FROM due_at) * 1000000)::bigint, idempotency_key FROM timer \
         WHERE execution_id = $1 AND kind = $2 AND fired_at IS NULL AND claimed_at IS NULL \
         AND disarmed_at IS NULL AND EXISTS (SELECT 1 FROM unnest($3::text[]) prefix \
           WHERE starts_with(idempotency_key, prefix)) \
         ORDER BY idempotency_key",
    )
    .bind(execution_id)
    .bind(LAPSE_KIND)
    .bind(&prefixes)
    .fetch_all(&mut *tx)
    .await?;
    rows.into_iter()
        .map(|(scope, due, key)| {
            let due = jiff::Timestamp::from_microsecond(due).map_err(ExecutorError::Instant)?;
            Ok((scope::ScopeId(scope), LAPSE_KIND.to_owned(), due, key))
        })
        .collect()
}
