// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A callback's answer applied: its outputs bound, the task moved, and what
//! its move ends.

use super::{Calling, DispatchError};
use crate::execution::{Change, ExecutionError, Write};
use crate::executor::task::Moved;
use crate::executor::{self, ExecutorError};
use crate::transition::Recording;
use crate::unit::Unit;
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::dispatch::outputs::{self};
use ferrotask_engine::dispatch::{Dispatchable, Target, Values};
use ferrotask_engine::history::{Attribution, Header};
use ferrotask_operator_api::settings::schema::Parameter;
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use uuid::Uuid;

/// Binds `outputs` through the `output_map` of `dispatchable`'s call once
/// the callback finished the task `called`, and writes the values with
/// their events, attributed to the callback's sender.
pub(super) async fn bind_outputs(
    unit: &mut Unit<'_>,
    (execution_id, called): (Uuid, &TaskExecution),
    (dispatchable, outputs): (&Dispatchable, (&Values, &[Parameter])),
    calling: &Calling<'_>,
    recording: Recording<'_>,
) -> Result<crate::history::Head, DispatchError> {
    if called.state != TaskState::Completed {
        return Err(DispatchError::OutputUnfinished);
    }
    let Target::SystemRequest { call, .. } = dispatchable.target() else {
        return Err(DispatchError::OutputsNoCall);
    };
    let state = unit.state(execution_id, recording.subject).await?;
    let attribution = Attribution::new(EventSource::Callback, Some(calling.sender.clone()))?;
    let bound = outputs::bind(
        &state.definition,
        call,
        outputs,
        &state.work_plan.record.uid,
        &Header::new(calling.now, attribution),
    )?;
    Ok(unit
        .write(
            execution_id,
            &Change {
                values: bound.values.iter().collect(),
                ..Change::default()
            },
            bound.events,
            recording,
        )
        .await?)
}

/// Writes `task` over its row at `expected` with `events`.
pub(super) async fn write(
    tx: &mut Unit<'_>,
    execution_id: Uuid,
    task: &TaskExecution,
    expected: i64,
    events: Vec<ferrotask_engine::history::Pending>,
    recording: Recording<'_>,
) -> Result<crate::history::Head, DispatchError> {
    let record = ItemExecution::from(task.clone());
    match tx
        .write(
            execution_id,
            &Change {
                items: vec![Write::Changed {
                    record: &record,
                    row_version: expected,
                }],
                ..Change::default()
            },
            events,
            recording,
        )
        .await
    {
        Ok(head) => Ok(head),
        Err(ExecutorError::Execution(ExecutionError::Conflict)) => {
            Err(DispatchError::Conflict { expected })
        }
        Err(error) => Err(error.into()),
    }
}

/// Runs the engine's moves after `task`'s move.
pub(super) async fn after<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    task: &TaskExecution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Option<crate::history::Head>, DispatchError> {
    Ok(executor::task::after_move(
        tx,
        cdr,
        &Moved {
            execution_id,
            task,
            now,
        },
        recording,
    )
    .await?)
}

/// Whether `task` has ended.
pub(super) fn lifecycle_ended(task: &TaskExecution) -> Result<bool, DispatchError> {
    Ok(ferrotask_engine::lifecycle::outcome(&task.state)
        .map_err(ExecutorError::State)?
        .is_terminal())
}
