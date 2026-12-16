// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The steps of ending an execution: each open task ended with its event,
//! and the hold opened on a person's started task (PROC 2.0.0 draft,
//! "Execution operations").

use super::{Act, EndError, Ended, Ending, OpenTask, Work};
use crate::history::{self, EventRefusal, Moved, Verb};
use crate::lifecycle::{self, Cause, EngineMove, Item};
use crate::moves::hold::{self, Subject};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::execution::hold_cause::HoldCause;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;

/// Ends one open task into `ended`.
pub(super) fn end_task(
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
            hold(open, ending, act, ended, hold_uid())?;
            return Ok(());
        }
    };
    let cause = Cause::Engine(engine);
    let to = lifecycle::transition(item, &task.state, &verb, &cause).map_err(refused)?;
    if lifecycle::sends_cancellation(&task.state, &cause) {
        let correlation_id = task
            .correlation_id
            .clone()
            .ok_or_else(|| EndError::NoCorrelation(task.uid.clone()))?;
        ended.events.push(history::event(
            act.header(),
            Verb::Dispatch {
                correlation_id,
                kind: DispatchKind::CancelSent,
                outcome: None,
            },
            None,
        )?);
    }
    let mut moved = task.clone();
    moved.state = to.clone();
    moved.end_time = Some(Box::new(act.at.clone()));
    ended
        .events
        .push(Moved::checked(verb, to).event(act.header(), task, &moved)?);
    let task = moved;
    ended.tasks.push(task);
    Ok(())
}

/// Opens the hold on a person's started task, with the event that
/// creates it.
fn hold(
    open: &OpenTask<'_>,
    ending: &Ending,
    act: &Act<'_>,
    ended: &mut Ended,
    uid: HierObjectId,
) -> Result<(), EventRefusal> {
    let hold = hold::record(
        Subject {
            uid,
            work_plan_execution: ended.execution.uid.clone(),
            task_execution: open.execution.uid.clone(),
        },
        HoldCause::ExecutionEnd,
        ending.hold_outcome(),
        None,
        act.at.clone(),
    );
    ended
        .events
        .push(history::record(act.header(), None, &hold)?.ok_or(EventRefusal::Unchanged)?);
    ended.holds.push(hold);
    Ok(())
}
