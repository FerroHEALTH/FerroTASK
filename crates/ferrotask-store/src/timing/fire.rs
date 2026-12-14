// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A fired timer's effect, in the scheduler's claim transaction.
//!
//! PROC 2.0.0 draft, "Timing and events": a start event occurs, an
//! `earliest_start` reads the gate again, a timeout applies its outcome to
//! the open tasks of its item, and an exit ends its scope.

use super::gate::gate;
use super::repeat::deferral_fired;
use super::{Fired, Record, changed, insert_holds, live_scope, mark, write};

use ferrotask_engine::arm::timeout::{self, Notified, Timeout};
use ferrotask_engine::arm::{self, Slot};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::exit::{self, Exit, Exited, SettledItem};
use ferrotask_engine::history::{Attribution, Pending};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::ExecutionError;
use crate::executor::{ExecutorError, minter};
use crate::scope::{self, ScopeId, ScopeKind};
use crate::timer::DueTimer;
use crate::transition::Recording;
use crate::unit::{Kept, State, Unit};

/// Applies the effect of the timer `due`, claimed in `tx`, at `now`, and
/// the step after each move it makes, and returns what it did.
///
/// A reach those steps make resolves its focus and parallel instances
/// through `cdr`, the port acting for FerroTASK's service identity.
///
/// # Errors
///
/// Returns [`ExecutorError::Slot`] for a kind that names no timer of an
/// item, [`ExecutorError::Execution`] when the timer's scope names no record
/// of the execution, and another [`ExecutorError`] for a step the engine
/// refuses or a read or write that fails; the caller rolls `tx` back and
/// clears `kept`.
///
/// The step starts from the state `kept` holds for the timer's execution,
/// which an earlier timer of the batch read in `tx`, and leaves its own in
/// `kept` for the next one.
pub async fn fire<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    kept: &mut Kept,
    cdr: &C,
    due: &DueTimer,
    recording: Recording<'_>,
    now: &ZonedDateTime,
) -> Result<Fired, ExecutorError> {
    let mut unit = Unit::resuming(tx, kept, due.execution_id);
    let fired = fire_in(&mut unit, cdr, due, recording, now).await?;
    unit.keep(kept);
    Ok(fired)
}

/// Applies the effect of the timer `due` in `tx`, as [`fire`] does.
async fn fire_in<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    due: &DueTimer,
    recording: Recording<'_>,
    now: &ZonedDateTime,
) -> Result<Fired, ExecutorError> {
    if due.kind == crate::allocation::LAPSE_KIND {
        return crate::allocation::lapse_fired(tx, due, recording, now).await;
    }
    let slot: Slot = due.kind.parse().map_err(ExecutorError::Slot)?;
    if slot == Slot::Deferral {
        return Box::pin(deferral_fired(tx, cdr, due, recording, now)).await;
    }
    let execution_id = due.execution_id;
    let record_uid = scope_record(tx, execution_id, due.scope).await?;
    let state = tx.state(execution_id, recording.keys()).await?;
    let record = state
        .record(record_uid)
        .ok_or(ExecutionError::Inconsistent)?;
    let item_id = state
        .specs_of(record.held())
        .map(|(item_id, _)| item_id.to_owned())
        .ok_or(ExecutorError::NotInDefinition)?;
    let fired_event = arm::fired(record.uid(), &item_id, now)?;
    let mut fired = Fired {
        item_id,
        slot: slot.to_string(),
        moved: 0,
        notify: None,
    };
    let moved = match slot {
        Slot::Start(index) => {
            write(tx, execution_id, &[], &[], vec![fired_event], recording).await?;
            mark(tx, execution_id, due.scope, &format!("start/{index}")).await?;
            gate(
                tx,
                execution_id,
                record.uid(),
                Attribution::timer(),
                now,
                recording,
            )
            .await?
            .into_iter()
            .collect()
        }
        Slot::EarliestStart => {
            write(tx, execution_id, &[], &[], vec![fired_event], recording).await?;
            gate(
                tx,
                execution_id,
                record.uid(),
                Attribution::timer(),
                now,
                recording,
            )
            .await?
            .into_iter()
            .collect()
        }
        Slot::Timeout => {
            let (moved, notify) =
                timed_out(tx, &state, &record, fired_event, now, recording).await?;
            fired.notify = notify;
            moved
        }
        Slot::Exit(index) => {
            exit_item(
                tx,
                &state,
                &record,
                index,
                Some(fired_event),
                (Attribution::timer(), None),
                now,
                recording,
            )
            .await?
        }
        Slot::Branch(index) => {
            write(tx, execution_id, &[], &[], vec![fired_event], recording).await?;
            Box::pin(crate::choice::occurred(
                tx,
                cdr,
                execution_id,
                record.uid(),
                index,
                now,
                recording,
            ))
            .await?
        }
        Slot::Deferral => Vec::new(),
    };
    fired.moved =
        crate::executor::task::after_moves(tx, cdr, execution_id, moved, now, recording).await?;
    Ok(fired)
}

/// The record whose timer the scope `scope` holds: a task plan, group or
/// task execution's own, or for a branch's scope, its choice group's.
async fn scope_record(
    tx: &mut PgConnection,
    execution_id: Uuid,
    scope: ScopeId,
) -> Result<Uuid, ExecutorError> {
    Ok(scope::scopes(tx, execution_id)
        .await?
        .into_iter()
        .find(|row| row.id == scope)
        .filter(|row| {
            matches!(
                row.kind,
                ScopeKind::TaskPlan
                    | ScopeKind::Group
                    | ScopeKind::TaskExecution
                    | ScopeKind::Branch
            )
        })
        .map(|row| row.record)
        .ok_or(ExecutionError::Inconsistent)?)
}

/// Applies the timeout of `record` to the open tasks of its item, after
/// its `timer_fired` event.
async fn timed_out(
    tx: &mut Unit<'_>,
    state: &State,
    record: &Record,
    fired: Pending,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(Vec<TaskExecution>, Option<&'static str>), ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let (_, specs) = state
        .specs_of(record.held())
        .ok_or(ExecutorError::NotInDefinition)?;
    let spec = specs.timeout.ok_or(ExecutorError::NotInDefinition)?;
    let open = state.open_in(record)?;
    let scope = open
        .iter()
        .map(|(task, _)| state.open_task(task))
        .collect::<Result<Vec<_>, _>>()?;
    let mut mint = minter()?;
    let done = timeout::apply(
        &Timeout {
            spec,
            scope: &scope,
            work_plan_execution: &state.work_plan.record.uid,
            now,
        },
        &mut mint,
    )
    .map_err(|error| ExecutorError::Timeout(Box::new(error)))?;
    let notify = done.notify.map(|notified| match notified {
        Notified::Performers(_) => "performers",
        Notified::Owners => "owners",
    });
    insert_holds(tx, execution_id, &done.holds).await?;
    let items = changed(state, done.tasks.clone());
    let mut events = vec![fired];
    events.extend(done.events);
    write(tx, execution_id, &[], &items, events, recording).await?;
    Ok((done.tasks, notify))
}

/// Applies exit `index` of `record`, after the `timer_fired` event `fired`
/// when a timer triggered it, and records it as waiting in the record's
/// scope while work in it is still open.
#[expect(
    clippy::too_many_arguments,
    reason = "one exit reads the records, the trigger and the history's recording"
)]
pub(super) async fn exit_item(
    tx: &mut Unit<'_>,
    state: &State,
    record: &Record,
    index: usize,
    fired: Option<Pending>,
    (attribution, proposal): (Attribution, Option<HierObjectId>),
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    let (_, specs) = state
        .specs_of(record.held())
        .ok_or(ExecutorError::NotInDefinition)?;
    let spec = specs.exit.ok_or(ExecutorError::NotInDefinition)?;
    let open = state.open_in(record)?;
    let scope_tasks = open
        .iter()
        .map(|(task, _)| state.open_task(task))
        .collect::<Result<Vec<_>, _>>()?;
    let item = match record {
        Record::Plan(plan, _) => Exited::Plan(plan),
        Record::Group(group, _) => Exited::Group(group),
        Record::Task(task) => Exited::Task(task),
    };
    let mut mint = minter()?;
    let exiting = exit::exit(
        &Exit {
            spec,
            item,
            scope: &scope_tasks,
            work_plan_execution: &state.work_plan.record.uid,
            attribution,
            proposal,
            now,
        },
        &mut mint,
    )
    .map_err(|error| ExecutorError::Exit(Box::new(error)))?;
    insert_holds(tx, execution_id, &exiting.holds).await?;
    let scope = live_scope(tx, execution_id, record.uid()).await?;
    let mut items = changed(state, exiting.tasks.clone());
    let mut plans = Vec::new();
    let mut events: Vec<Pending> = fired.into_iter().collect();
    events.extend(exiting.events);
    if let Some(settled) = exiting.settled {
        match (settled.item, record) {
            (SettledItem::Group(group), Record::Group(_, row_version)) => {
                items.push((ItemExecution::from(group), Some(*row_version)));
            }
            (SettledItem::Plan(plan), Record::Plan(_, row_version)) => {
                plans.push((plan, *row_version));
            }
            _ => {}
        }
        events.extend(settled.events);
    } else {
        let scope = scope.ok_or(ExecutionError::Inconsistent)?;
        mark(tx, execution_id, scope, &format!("exit/{index}")).await?;
    }
    write(tx, execution_id, &plans, &items, events, recording).await?;
    Ok(exiting.tasks)
}
