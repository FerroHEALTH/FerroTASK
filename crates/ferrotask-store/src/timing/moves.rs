// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The moves a timer or a settled item makes on a plan's items, each recorded.

use super::{Held, Record, conditions, ended, fire, live_scope, mark, repeat, write};
use crate::execution::{self};
use crate::executor::ExecutorError;
use crate::transition::Recording;
use crate::unit::{State, Unit};
use ferrotask_engine::arm::{Slot, events};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::exit::{self, Exited, SettledItem};
use ferrotask_engine::history::Attribution;
use fire::exit_item;
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use repeat::until_moved;
use uuid::Uuid;

/// Settles every exit that waited on open work once its scope has none:
/// a group or a plan takes the exit's outcome, and an exited task that
/// `moved` ended records its `exited` event.
pub(super) async fn settle(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    moved: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), ExecutorError> {
    if !conditions::any_item(
        &tx.state(execution_id, recording.keys()).await?.definition,
        |specs| specs.exit.is_some(),
    ) {
        return Ok(());
    }
    let waiting: Vec<(Uuid, String, Uuid)> = sqlx::query_as(
        "SELECT o.scope_id, o.mark, s.record_uid FROM occurrence o \
         JOIN scope s ON s.scope_id = o.scope_id \
         WHERE o.execution_id = $1 AND o.mark LIKE 'exit/%' ORDER BY o.occurred_at, o.mark",
    )
    .bind(execution_id)
    .fetch_all(&mut **tx)
    .await?;
    for (scope, mark, record_uid) in waiting {
        let state = tx.state(execution_id, recording.keys()).await?;
        let Some(record) = state.record(record_uid) else {
            continue;
        };
        let outcome = state
            .specs_of(record.held())
            .and_then(|(_, specs)| specs.exit)
            .map(|spec| spec.outcome.clone().unwrap_or(ExitOutcome::Cancelled))
            .ok_or(ExecutorError::NotInDefinition)?;
        let (item, mut plans, mut items) = match &record {
            Record::Task(task) if task.uid == moved.uid && ended(&task.state)? => {
                (Exited::Task(task), Vec::new(), Vec::new())
            }
            Record::Group(group, _) if state.open_in(&record)?.is_empty() => {
                (Exited::Group(group), Vec::new(), Vec::new())
            }
            Record::Plan(plan, _) if state.open_in(&record)?.is_empty() => {
                (Exited::Plan(plan), Vec::new(), Vec::new())
            }
            Record::Task(..) | Record::Group(..) | Record::Plan(..) => continue,
        };
        let settled = exit::settle(item, &outcome, now)
            .map_err(|error| ExecutorError::Exit(Box::new(error)))?;
        match (settled.item, &record) {
            (SettledItem::Group(group), Record::Group(_, row_version)) => {
                items.push((ItemExecution::from(group), Some(*row_version)));
            }
            (SettledItem::Plan(plan), Record::Plan(_, row_version)) => {
                plans.push((plan, *row_version));
            }
            _ => {}
        }
        sqlx::query("DELETE FROM occurrence WHERE scope_id = $1 AND mark = $2")
            .bind(scope)
            .bind(&mark)
            .execute(&mut **tx)
            .await?;
        write(tx, execution_id, &plans, &items, settled.events, recording).await?;
    }
    Ok(())
}

/// Lets the `ITEM_EVENT`s occur that the move of `moved` makes occur in
/// every other open item of its task plan execution, when `moved` is the
/// most recent execution of its item.
pub(super) async fn item_moved<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    state: &State,
    moved: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let execution_id = state.work_plan.execution_id;
    if !state.latest(moved) {
        return Ok(Vec::new());
    }
    let mut more = Box::pin(until_moved(tx, cdr, state, moved, now, recording)).await?;
    let state = tx.state(execution_id, recording.keys()).await?;
    let mut open = Vec::new();
    for (group, row_version) in state.groups() {
        if group.plan_execution == moved.plan_execution && !ended(&group.state)? {
            open.push(Held::Group(group, row_version));
        }
    }
    for (task, _) in state.tasks() {
        if task.plan_execution == moved.plan_execution
            && task.uid != moved.uid
            && !ended(&task.state)?
        {
            open.push(Held::Task(task));
        }
    }
    let waiting: Vec<(Record, Vec<Slot>)> = open
        .into_iter()
        .filter_map(|held| {
            let (_, specs) = state.specs_of(held)?;
            let slots = events::item_events(&specs, &moved.item_id, &moved.state);
            (!slots.is_empty()).then(|| (held.to_owned(), slots))
        })
        .collect();
    for (record, slots) in waiting {
        for slot in slots {
            match slot {
                Slot::Start(index) => {
                    if let (Record::Task(..), Some(scope)) =
                        (&record, live_scope(tx, execution_id, record.uid()).await?)
                    {
                        mark(tx, execution_id, scope, &format!("start/{index}")).await?;
                    }
                }
                Slot::Exit(index) => {
                    let current = tx.state(execution_id, recording.keys()).await?;
                    let Some(fresh) = current.record(execution::uuid(record.uid())?) else {
                        continue;
                    };
                    let gone = match &fresh {
                        Record::Group(group, _) => ended(&group.state)?,
                        Record::Task(task) => ended(&task.state)?,
                        Record::Plan(..) => false,
                    };
                    if gone {
                        continue;
                    }
                    more.extend(
                        exit_item(
                            tx,
                            &current,
                            &fresh,
                            index,
                            None,
                            (Attribution::system(), None),
                            now,
                            recording,
                        )
                        .await?,
                    );
                }
                Slot::Branch(index) => {
                    if let Record::Group(group, _) = &record
                        && group.chosen_branch.is_none()
                    {
                        more.extend(
                            Box::pin(crate::choice::occurred(
                                tx,
                                cdr,
                                execution_id,
                                record.uid(),
                                index,
                                now,
                                recording,
                            ))
                            .await?,
                        );
                    }
                }
                Slot::Timeout | Slot::EarliestStart | Slot::Deferral => {}
            }
        }
    }
    Ok(more)
}
