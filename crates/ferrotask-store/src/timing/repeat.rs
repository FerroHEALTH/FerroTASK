// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The sequential repeat after a move (PROC 2.0.0 draft, "Repetition").
//!
//! The `until` a move makes occur, the next iteration once one ends, and
//! the deferral an `until_condition` asks for with the timer that ends it.

use super::{
    Fired, Resolving, create, deferral, ended, ended_on_reach, mark, occurred, read_by, resolve,
    scope_of, service, write,
};

use ferrotask_engine::arm::{self, RecordTimers, Slot, Timer, events};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::execution::Act;
use ferrotask_engine::history::{Attribution, Header};
use ferrotask_engine::phase::{self, Place};
use ferrotask_engine::repeat::sequential::{self, Bounds, Ended, Iteration, Next, UntilCondition};
use ferrotask_engine::repeat::until;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::execution::group_execution::GroupExecution;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::appointment::Booked;
use crate::execution::{self, ExecutionError};
use crate::executor::{ExecutorError, minter};
use crate::keys::Keys;
use crate::scope::ScopeId;
use crate::timer::{self, DueTimer, NewTimer};
use crate::transition::Recording;
use crate::unit::{State, Unit};
use crate::watch::arm_reach;

/// Records the `until` that the move of `moved` makes occur, an
/// `ITEM_EVENT`, for each sequential repeat of its task plan execution
/// whose most recent iteration is open, deferred or `moved` itself, in the
/// scope of that iteration, which the repeat's next iteration reads.
///
/// No further iteration starts after it: a deferred repeat ends, and a
/// further iteration still waiting at its gate is cancelled. Returns the
/// tasks those moved.
pub(super) async fn until_moved<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    state: &State,
    moved: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let deferrals = deferred(tx, state).await?;
    let records: Vec<(Iterated<'_>, &TaskState)> = state
        .items
        .iter()
        .map(|stored| match &stored.record {
            ItemExecution::TaskExecution(task) => (Iterated::from(&**task), &task.state),
            ItemExecution::GroupExecution(group) => (Iterated::from(&**group), &group.state),
        })
        .collect();
    let mut ending = Vec::new();
    let mut waiting = Vec::new();
    for (record, record_state) in &records {
        if record.plan_execution != &moved.plan_execution || record.iteration.is_none() {
            continue;
        }
        let deferral = deferrals.iter().find(|deferral| {
            execution::uuid(record.uid).is_ok_and(|uid| uid == deferral.iteration)
        });
        if ended(record_state)? && record.uid != &moved.uid && deferral.is_none() {
            continue;
        }
        let occurs = phase::plan_item(&state.definition, record.item_id)
            .and_then(phase::repeat_of)
            .filter(|repeat| repeat.parallel != Some(true))
            .is_some_and(|repeat| events::until_occurs(repeat, &moved.item_id, &moved.state));
        let latest = records.iter().all(|(other, _)| {
            other.item_id != record.item_id
                || other.plan_execution != record.plan_execution
                || other.parent != record.parent
                || other.iteration <= record.iteration
        });
        if !occurs || !latest {
            continue;
        }
        if let Some(scope) = scope_of(tx, execution_id, record.uid).await? {
            mark(tx, execution_id, scope, UNTIL).await?;
        }
        let place = (record.uid.clone(), record.parent.cloned());
        if let Some(deferral) = deferral {
            ending.push((deferral.clone(), place));
        } else if **record_state == TaskState::Planned
            && record.uid != &moved.uid
            && record.iteration.is_some_and(|number| number > 1)
        {
            // NOTE: PROC 2.0.0 draft, REPEAT_SPEC: `until` is an event after which no further
            // iteration starts, so a further iteration still waiting at its gate never starts.
            waiting.push(place);
        }
    }
    let mut more = Vec::new();
    for (deferral, (_, parent)) in ending {
        end_deferral(tx, execution_id, &deferral).await?;
        more.extend(
            crate::advance::after(
                tx,
                cdr,
                execution_id,
                Place {
                    plan_execution: &moved.plan_execution,
                    parent: parent.as_ref(),
                },
                now,
                recording,
            )
            .await?,
        );
    }
    for (uid, parent) in waiting {
        let current = tx.state(execution_id, recording.keys()).await?;
        more.extend(
            crate::advance::close(tx, execution_id, &current, &[uid], now, recording).await?,
        );
        more.extend(
            crate::advance::after(
                tx,
                cdr,
                execution_id,
                Place {
                    plan_execution: &moved.plan_execution,
                    parent: parent.as_ref(),
                },
                now,
                recording,
            )
            .await?,
        );
    }
    Ok(more)
}

/// The mark of a sequential repeat's `until` that is no timer event.
const UNTIL: &str = "until";

/// The mark of a sequential repeat whose next iteration its unknown
/// `until_condition` defers, in the scope of the iteration that ended.
const DEFERRED: &str = "deferred";

/// An iteration of a sequential repeat that ended: a task's or a group's
/// execution.
pub(super) struct Iterated<'a> {
    pub(super) uid: &'a HierObjectId,
    pub(super) item_id: &'a str,
    pub(super) plan_execution: &'a HierObjectId,
    pub(super) parent: Option<&'a HierObjectId>,
    pub(super) iteration: Option<i32>,
    pub(super) start_time: Option<&'a Iso8601DateTime>,
    pub(super) earliest_start: Option<&'a Iso8601DateTime>,
    pub(super) end_time: Option<&'a Iso8601DateTime>,
}

impl<'a> From<&'a TaskExecution> for Iterated<'a> {
    fn from(task: &'a TaskExecution) -> Self {
        Self {
            uid: &task.uid,
            item_id: &task.item_id,
            plan_execution: &task.plan_execution,
            parent: task.parent.as_ref(),
            iteration: task.iteration,
            start_time: task.start_time.as_deref(),
            earliest_start: task.earliest_start.as_deref(),
            end_time: task.end_time.as_deref(),
        }
    }
}

impl<'a> From<&'a ItemExecution> for Iterated<'a> {
    fn from(record: &'a ItemExecution) -> Self {
        match record {
            ItemExecution::TaskExecution(task) => Self::from(&**task),
            ItemExecution::GroupExecution(group) => Self::from(&**group),
        }
    }
}

impl<'a> From<&'a GroupExecution> for Iterated<'a> {
    fn from(group: &'a GroupExecution) -> Self {
        Self {
            uid: &group.uid,
            item_id: &group.item_id,
            plan_execution: &group.plan_execution,
            parent: group.parent.as_ref(),
            iteration: group.iteration,
            start_time: group.start_time.as_deref(),
            earliest_start: group.earliest_start.as_deref(),
            end_time: group.end_time.as_deref(),
        }
    }
}

/// Creates the next iteration of a sequential repeat whose iteration, the
/// group execution `group`, ended by its aggregate state.
///
/// The new iteration is created `planned` with its timers and the one that
/// wakes it at its gate, so it moves no task.
///
/// # Errors
///
/// As [`super::fire::fire`].
pub async fn iterate_group<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    group: &GroupExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    iterate(tx, cdr, execution_id, Iterated::from(group), now, recording).await
}

/// Creates the next iteration of the sequential repeat whose iteration
/// `moved` just ended, with its timers and the one that wakes it at its
/// gate.
pub(super) async fn iterate<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    moved: Iterated<'_>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let Some(number) = moved.iteration else {
        return Ok(Vec::new());
    };
    let state = tx.state(execution_id, recording.keys()).await?;
    let Some(item) = phase::plan_item(&state.definition, moved.item_id) else {
        return Ok(Vec::new());
    };
    let Some(repeat) = phase::repeat_of(item).filter(|repeat| repeat.parallel != Some(true)) else {
        return Ok(Vec::new());
    };
    let bounds = bounds(tx, &state, repeat, &moved, recording).await?;
    let last = last_iteration(tx, &state, &moved, number, now, recording).await?;
    let caller = service(recording)?;
    let at = Header::new(now, Attribution::system()).time().clone();
    let act = Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    let mut mint = minter()?;
    let booked = Booked::read(tx, execution_id, &state.definition, recording.subject).await?;
    let next = sequential::next(
        &Ended {
            item,
            task_definitions: &state.task_definitions,
            place: Place {
                plan_execution: moved.plan_execution,
                parent: moved.parent,
            },
            last: last.0,
            reached: last.1,
            bounds,
            timeline: state.timeline()?,
            appointments: &booked,
            act: &act,
            now,
        },
        &mut mint,
    )
    .map_err(|error| ExecutorError::Sequential(Box::new(error)))?;
    let mut next = match next {
        Next::Iteration(next) => *next,
        Next::Deferred => {
            defer(tx, &state, &moved, recording).await?;
            return Ok(Vec::new());
        }
        Next::Ends(_) => return Ok(Vec::new()),
    };
    let bound = resolve(
        tx,
        cdr,
        &state,
        &mut next.reached,
        Resolving {
            execution_id,
            act: &act,
            now,
            recording,
        },
        &mut mint,
    )
    .await?;
    let ended_tasks = ended_on_reach(&next.reached)?;
    let mut created_events = std::mem::take(&mut next.reached.events);
    let mut armed = arm::stamp(
        &mut next.reached,
        &mut created_events,
        arm::Plans {
            known: &state.plan_records(),
            started: &[],
        },
        &state.definition,
        now.timestamp(),
        state.timeline()?,
        &booked,
    )?;
    let (record, wake) = next.wake;
    match armed.iter_mut().find(|armed| armed.record == record) {
        Some(found) => found.timers.push(wake),
        None => armed.push(RecordTimers {
            record,
            timers: vec![wake],
            branches: Vec::new(),
        }),
    }
    let items: Vec<ItemExecution> = next
        .reached
        .groups
        .into_iter()
        .map(ItemExecution::from)
        .chain(next.reached.tasks.into_iter().map(ItemExecution::from))
        .collect();
    let mut events = next.events;
    events.extend(created_events);
    create(tx, execution_id, &items, &bound, events, recording).await?;
    let key = recording.subject;
    arm_reach(tx, execution_id, &state.definition, &armed, &items, key).await?;
    Ok(ended_tasks)
}

/// A sequential repeat whose next iteration its unknown `until_condition`
/// defers, while the scope enclosing its ended iteration is live.
#[derive(Debug, Clone)]
pub(crate) struct Deferral {
    /// The iteration that ended.
    pub(crate) iteration: Uuid,
    /// Its scope, left, which holds the mark.
    scope: ScopeId,
    /// The live scope that encloses it, which holds the deferral's timer.
    enclosing: ScopeId,
}

/// The deferrals of `execution_id` whose enclosing scope is live, in the
/// order they were recorded.
pub(super) async fn deferrals(
    tx: &mut PgConnection,
    execution_id: Uuid,
) -> Result<Vec<Deferral>, ExecutorError> {
    let rows: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT s.record_uid, o.scope_id, e.scope_id FROM occurrence o \
         JOIN scope s ON s.scope_id = o.scope_id \
         JOIN scope e ON e.scope_id = s.enclosing_scope \
         WHERE o.execution_id = $1 AND o.mark = $2 AND e.left_at_seq IS NULL \
         ORDER BY o.occurred_at, s.record_uid",
    )
    .bind(execution_id)
    .bind(DEFERRED)
    .fetch_all(&mut *tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(iteration, scope, enclosing)| Deferral {
            iteration,
            scope: ScopeId(scope),
            enclosing: ScopeId(enclosing),
        })
        .collect())
}

/// The deferrals of the execution of `state`, none when no record of it
/// iterates; an ended iteration whose repeat is deferred keeps its
/// repeated item open in its group's aggregate.
///
/// # Errors
///
/// Returns an [`ExecutorError`] when the read fails.
pub(crate) async fn deferred(
    tx: &mut PgConnection,
    state: &State,
) -> Result<Vec<Deferral>, ExecutorError> {
    if !state.iterates() {
        return Ok(Vec::new());
    }
    deferrals(tx, state.work_plan.execution_id).await
}

/// The key of the timer that ends the deferral of the iteration `uid`.
fn deferral_key(uid: &HierObjectId) -> String {
    format!("{}/{}", uid.value(), Slot::Deferral)
}

/// Records that the iteration `moved` ended with its next iteration
/// deferred, and arms, in the live scope that encloses it, the timer that
/// ends the deferral at the timeout the iteration was armed with.
async fn defer(
    tx: &mut PgConnection,
    state: &State,
    moved: &Iterated<'_>,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let scope = scope_of(tx, execution_id, moved.uid)
        .await?
        .ok_or(ExecutionError::Inconsistent)?;
    mark(tx, execution_id, scope, DEFERRED).await?;
    let enclosing: Option<Uuid> = sqlx::query_scalar(
        "SELECT e.scope_id FROM scope s JOIN scope e ON e.scope_id = s.enclosing_scope \
         WHERE s.scope_id = $1 AND e.left_at_seq IS NULL",
    )
    .bind(scope.0)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(enclosing) = enclosing else {
        return Ok(());
    };
    let reached = crate::rearm::reached(tx, execution_id, recording.keys())
        .await
        .map_err(|error| ExecutorError::Read(Box::new(error)))?;
    let reached = reached
        .get(&execution::uuid(moved.uid)?)
        .copied()
        .ok_or(ExecutionError::Inconsistent)?;
    let booked = Booked::read(tx, execution_id, &state.definition, recording.subject).await?;
    let Some(due) = deferral::due(
        &state.definition,
        state.plan_id(moved.plan_execution),
        moved.item_id,
        (reached, state.timeline()?),
        &booked,
    )?
    else {
        return Ok(());
    };
    let kind = Slot::Deferral.to_string();
    let key = deferral_key(moved.uid);
    timer::arm(
        tx,
        &NewTimer {
            execution_id,
            scope: ScopeId(enclosing),
            kind: &kind,
            due_at: due,
            rule: None,
            idempotency_key: &key,
        },
    )
    .await
    .map_err(ExecutorError::Timer)?;
    Ok(())
}

/// Ends `deferral`: its mark is removed and its timer disarmed.
pub(super) async fn end_deferral(
    tx: &mut PgConnection,
    execution_id: Uuid,
    deferral: &Deferral,
) -> Result<(), ExecutorError> {
    sqlx::query("DELETE FROM occurrence WHERE scope_id = $1 AND mark = $2")
        .bind(deferral.scope.0)
        .bind(DEFERRED)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE timer SET disarmed_at = clock_timestamp() \
         WHERE execution_id = $1 AND scope_id = $2 AND idempotency_key = $3 \
           AND fired_at IS NULL AND claimed_at IS NULL AND disarmed_at IS NULL",
    )
    .bind(execution_id)
    .bind(deferral.enclosing.0)
    .bind(deferral_key(&HierObjectId::from(deferral.iteration)))
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// The iteration `uid` of `state`, a task's or a group's execution.
pub(super) fn iteration_of(state: &State, uid: Uuid) -> Result<ItemExecution, ExecutorError> {
    let uid = HierObjectId::from(uid);
    state
        .items
        .iter()
        .map(|stored| &stored.record)
        .find(|record| match record {
            ItemExecution::TaskExecution(task) => task.uid == uid,
            ItemExecution::GroupExecution(group) => group.uid == uid,
        })
        .cloned()
        .ok_or_else(|| ExecutionError::Inconsistent.into())
}

/// Applies the deferral timer `due`: the deferral it ends is recorded as
/// fired and ended, and the repeated item ends as its iterations stand.
pub(super) async fn deferral_fired<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    due: &DueTimer,
    recording: Recording<'_>,
    now: &ZonedDateTime,
) -> Result<Fired, ExecutorError> {
    let execution_id = due.execution_id;
    let iteration = due
        .idempotency_key
        .strip_suffix(&format!("/{}", Slot::Deferral))
        .and_then(|uid| uid.parse::<Uuid>().ok())
        .ok_or(ExecutionError::Inconsistent)?;
    let deferral = deferrals(tx, execution_id)
        .await?
        .into_iter()
        .find(|deferral| deferral.iteration == iteration)
        .ok_or(ExecutionError::Inconsistent)?;
    let state = tx.state(execution_id, recording.keys()).await?;
    let record = iteration_of(&state, iteration)?;
    let ended = Iterated::from(&record);
    let fired_event = arm::fired(ended.uid, ended.item_id, now)?;
    write(tx, execution_id, &[], &[], vec![fired_event], recording).await?;
    end_deferral(tx, execution_id, &deferral).await?;
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC and TIMEOUT_SPEC: the timeout ends the deferral, and
    // with no further iteration the repeated item ends as its last iteration ended.
    let moved = crate::advance::after(
        tx,
        cdr,
        execution_id,
        Place {
            plan_execution: ended.plan_execution,
            parent: ended.parent,
        },
        now,
        recording,
    )
    .await?;
    Ok(Fired {
        item_id: ended.item_id.to_owned(),
        slot: Slot::Deferral.to_string(),
        moved: crate::executor::task::after_moves(tx, cdr, execution_id, moved, now, recording)
            .await?,
        notify: None,
    })
}

/// The timers that end the deferrals of `execution_id`, each with the live
/// scope it is armed in, as a recovery after a restore arms them again.
///
/// # Errors
///
/// Returns an [`ExecutorError`] when a read fails or a timeout does not
/// compute.
pub(crate) async fn deferral_timers(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    keys: Keys<'_>,
) -> Result<Vec<(ScopeId, HierObjectId, Timer)>, ExecutorError> {
    let deferrals = deferrals(tx, execution_id).await?;
    if deferrals.is_empty() {
        return Ok(Vec::new());
    }
    let state = tx.state(execution_id, keys).await?;
    let reached = crate::rearm::reached(tx, execution_id, keys)
        .await
        .map_err(|error| ExecutorError::Read(Box::new(error)))?;
    let booked = Booked::read(tx, execution_id, &state.definition, keys.subject()).await?;
    let mut timers = Vec::new();
    for deferral in deferrals {
        let record = iteration_of(&state, deferral.iteration)?;
        let ended = Iterated::from(&record);
        let at = reached
            .get(&deferral.iteration)
            .copied()
            .ok_or(ExecutionError::Inconsistent)?;
        if let Some(due) = deferral::due(
            &state.definition,
            state.plan_id(ended.plan_execution),
            ended.item_id,
            (at, state.timeline()?),
            &booked,
        )? {
            timers.push((
                deferral.enclosing,
                ended.uid.clone(),
                Timer {
                    slot: Slot::Deferral,
                    due,
                },
            ));
        }
    }
    Ok(timers)
}

/// The repeat's own events and conditions after the iteration `moved`:
/// whether its `until` occurred, and its `until_condition` evaluated.
async fn bounds(
    tx: &mut Unit<'_>,
    state: &State,
    repeat: &RepeatSpec,
    moved: &Iterated<'_>,
    recording: Recording<'_>,
) -> Result<Bounds, ExecutorError> {
    Ok(Bounds {
        until_occurred: match scope_of(tx, state.work_plan.execution_id, moved.uid).await? {
            Some(scope) => occurred(tx, scope, UNTIL).await?,
            None => false,
        },
        until_condition: until_condition(tx, state, repeat, moved, recording).await?,
    })
}

/// `repeat`'s `until_condition` evaluated over the values the iteration
/// `moved` reads: for each variable, its value in the nearest enclosing
/// item execution that holds one, else the execution's own.
async fn until_condition(
    tx: &mut PgConnection,
    state: &State,
    repeat: &RepeatSpec,
    moved: &Iterated<'_>,
    recording: Recording<'_>,
) -> Result<UntilCondition, ExecutorError> {
    if repeat.until_condition.is_none() {
        return Ok(UntilCondition::NotSet);
    }
    let stored = execution::values(tx, state.work_plan.execution_id, recording.subject).await?;
    let values = read_by(state, moved.parent, &stored);
    until::evaluate(&state.definition, repeat, &values)
        .map_err(|error| ExecutorError::Until(Box::new(error)))
}

/// The iteration `moved` as it ended, and the instant its repeated item
/// was first reached.
async fn last_iteration(
    tx: &mut PgConnection,
    state: &State,
    moved: &Iterated<'_>,
    number: i32,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(Iteration, Timestamp), ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let created = crate::rearm::reached(tx, execution_id, recording.keys())
        .await
        .map_err(|error| ExecutorError::Read(Box::new(error)))?;
    let read = |value: Option<&Iso8601DateTime>| value.map(arm::instant).transpose();
    let end = read(moved.end_time)?.unwrap_or(now.timestamp());
    let own = created.get(&execution::uuid(moved.uid)?).copied();
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC, Iterations: an iteration that never started counts
    // from its gate, the `earliest_start` it was created with, else from its creation.
    let start = read(moved.start_time)?
        .or(read(moved.earliest_start)?)
        .or(own)
        .unwrap_or(end);
    let mut first = own.unwrap_or(end);
    for stored in &state.items {
        let (uid, item_id, plan_execution) = match &stored.record {
            ItemExecution::TaskExecution(task) => (&task.uid, &task.item_id, &task.plan_execution),
            ItemExecution::GroupExecution(group) => {
                (&group.uid, &group.item_id, &group.plan_execution)
            }
        };
        if item_id == moved.item_id
            && plan_execution == moved.plan_execution
            && let Some(at) = created.get(&execution::uuid(uid)?)
        {
            first = first.min(*at);
        }
    }
    Ok((Iteration { number, start, end }, first))
}
