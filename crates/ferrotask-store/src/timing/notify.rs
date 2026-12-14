// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a change of the facts a timing reads does.
//!
//! PROC 2.0.0 draft, "Timing and events": the deferred `until_condition`s
//! read again, the notification of a changed variable or an occurred
//! event, and the wake of a timer that becomes due.

use super::fire::exit_item;
use super::gate::regate;
use super::repeat::{Iterated, deferrals, end_deferral, iterate, iteration_of};
use super::{Record, conditions, ended, live_scope, mark, open_records, read_by, write};

use ferrotask_engine::arm::{Slot, events};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::history::Attribution;
use ferrotask_engine::phase::{self, Place};
use ferrotask_engine::repeat::sequential::UntilCondition;
use ferrotask_engine::repeat::until;
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use uuid::Uuid;

use crate::appointment::{self};
use crate::execution::{self};
use crate::executor::ExecutorError;
use crate::history::Head;
use crate::transition::Recording;
use crate::unit::{State, Unit};

/// Re-evaluates the deferred `until_condition`s that read `variable` once
/// its value changed, or every one when `variable` is `None`, and returns
/// how many tasks moved.
///
/// Each deferred sequential repeat of `execution_id` whose condition reads
/// the variable is evaluated in the caller's transaction, and each that is
/// now known resumes: `True`
/// ends the repeat, `False` or an absent-driven result creates the next
/// iteration, and unknown keeps it deferred (PROC 2.0.0 draft, `REPEAT_SPEC`
/// and "Data requirements and change detection").
///
/// # Errors
///
/// Returns [`ExecutorError::Until`] for a condition that cannot be
/// evaluated, and another [`ExecutorError`] for a step the engine refuses
/// or a read or write that fails; the caller rolls `tx` back.
pub async fn reevaluate<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    variable: Option<&str>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<usize, ExecutorError> {
    let mut moved = Vec::new();
    for deferral in deferrals(tx, execution_id).await? {
        let state = tx.state(execution_id, recording.keys()).await?;
        // NOTE: PROC 2.0.0 draft, "Aggregate state", Suspending an execution: while it is
        // suspended the engine evaluates no until_condition.
        if state.work_plan.record.status != ExecutionStatus::Active {
            break;
        }
        let record = iteration_of(&state, deferral.iteration)?;
        let ended = Iterated::from(&record);
        let Some(repeat) = phase::plan_item(&state.definition, ended.item_id)
            .and_then(phase::repeat_of)
            .filter(|repeat| repeat.parallel != Some(true))
        else {
            continue;
        };
        let stored = execution::values(tx, execution_id, recording.subject).await?;
        let values = read_by(&state, ended.parent, &stored);
        let known = match variable {
            Some(variable) => until::reevaluate(&state.definition, repeat, variable, &values),
            None => until::evaluate(&state.definition, repeat, &values).map(Some),
        }
        .map_err(|error| ExecutorError::Until(Box::new(error)))?;
        if matches!(
            known,
            None | Some(UntilCondition::Unknown | UntilCondition::NotSet)
        ) {
            continue;
        }
        end_deferral(tx, execution_id, &deferral).await?;
        moved.extend(
            iterate(
                tx,
                cdr,
                execution_id,
                Iterated::from(&record),
                now,
                recording,
            )
            .await?,
        );
        moved.extend(regate(tx, execution_id, ended.plan_execution, now, recording).await?);
        moved.extend(
            crate::advance::after(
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
            .await?,
        );
    }
    // NOTE: PROC 2.0.0 draft, "Data requirements and change detection": a change re-evaluates the choices waiting on it as well.
    moved.extend(
        Box::pin(crate::choice::settle_open(
            tx,
            cdr,
            execution_id,
            now,
            recording,
        ))
        .await?,
    );
    // NOTE: PROC 2.0.0 draft, "Data requirements and change detection": a change re-evaluates the exit conditions, triggers and preconditions that read it.
    moved.extend(
        Box::pin(conditions::evaluate(
            tx,
            execution_id,
            variable,
            now,
            recording,
        ))
        .await?,
    );
    let state = tx.state(execution_id, recording.keys()).await?;
    if conditions::any_armed(&state.definition) {
        for plan in &conditions::gated_by(&state, variable)? {
            moved.extend(regate(tx, execution_id, plan, now, recording).await?);
        }
    }
    crate::executor::task::after_moves(tx, cdr, execution_id, moved, now, recording).await
}

/// One `notify` of an execution: the notification's kind and who posts it.
#[derive(Debug, Clone, Copy)]
pub struct Notification<'a> {
    /// The notification kind.
    pub kind: &'a openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText,
    /// Who posts it, as the deployment knows the caller.
    pub poster: events::Poster<'a>,
    /// The caller, the event's `source` and `actor`.
    pub attribution: &'a Attribution,
    /// The coded reason the caller gave.
    pub reason: Option<&'a openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText>,
    /// The appointment a scheduling system reports beside it, if any.
    pub appointment: Option<&'a appointment::Report>,
}

/// Runs `notify` on the execution `execution_id` in one transaction (PROC
/// 2.0.0 draft, "Task operations", `notify`, and `NOTIFICATION_EVENT`).
///
/// Returns the history head of its `notification_received` event and how
/// many tasks moved.
///
/// The notification is recorded as `notification_received`, a reported
/// appointment derives the timers again (`crate::appointment`), and every
/// armed `NOTIFICATION_EVENT` of its kind in an open item occurs: a start
/// event is marked in its task's scope and the gates are read again, and
/// an exit ends its item's scope. While the execution is suspended an exit
/// is not evaluated ("Aggregate state", Suspending an execution). A
/// `from.party` expression is not evaluated, so an event that names one
/// admits no poster.
///
/// # Errors
///
/// Returns [`ExecutorError::Notify`] when an item waits for the kind and
/// no event of it admits the poster, and another [`ExecutorError`] when a
/// read or write fails; nothing is then stored.
pub async fn notify<C: CdrPort + Sync>(
    pool: &sqlx::PgPool,
    cdr: &C,
    execution_id: Uuid,
    notification: Notification<'_>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(Head, usize), ExecutorError> {
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let state = unit.state(execution_id, recording.keys()).await?;
    let records = open_records(&state)?;
    let waiting: Vec<events::Waiting<'_>> = records
        .iter()
        .filter_map(|record| {
            state
                .specs_of(record.held())
                .map(|(item_id, specs)| events::Waiting {
                    record: record.uid(),
                    item_id,
                    specs,
                    party: None,
                })
        })
        .collect();
    let notified = events::notify(
        notification.kind,
        &notification.poster,
        notification.attribution.clone(),
        notification.reason,
        &waiting,
        now,
    )?;
    let head = write(
        &mut unit,
        execution_id,
        &[],
        &[],
        vec![notified.event],
        recording,
    )
    .await?;
    appointment::reported(&mut unit, execution_id, notification.appointment, recording).await?;
    let active = state.work_plan.record.status == ExecutionStatus::Active;
    let mut moved = Vec::new();
    for (uid, _, slot) in &notified.occurred {
        let Some(record) = records.iter().find(|record| record.uid() == uid) else {
            continue;
        };
        match slot {
            Slot::Start(index) => {
                if let (Record::Task(..), Some(scope)) =
                    (record, live_scope(&mut unit, execution_id, uid).await?)
                {
                    mark(&mut unit, execution_id, scope, &format!("start/{index}")).await?;
                }
            }
            // NOTE: PROC 2.0.0 draft, "Aggregate state", Suspending an execution: while it is suspended the engine evaluates no exit.
            Slot::Exit(index) if active => {
                let attribution = notification.attribution.clone();
                moved.extend(
                    notified_exit(
                        &mut unit,
                        (execution_id, uid),
                        *index,
                        attribution,
                        now,
                        recording,
                    )
                    .await?,
                );
            }
            Slot::Branch(index) if active => {
                moved.extend(
                    Box::pin(crate::choice::occurred(
                        &mut unit,
                        cdr,
                        execution_id,
                        uid,
                        *index,
                        now,
                        recording,
                    ))
                    .await?,
                );
            }
            Slot::Exit(_)
            | Slot::Timeout
            | Slot::EarliestStart
            | Slot::Deferral
            | Slot::Branch(_) => {}
        }
    }
    for plan in active_plans(&state) {
        moved.extend(regate(&mut unit, execution_id, &plan, now, recording).await?);
    }
    let count =
        crate::executor::task::after_moves(&mut unit, cdr, execution_id, moved, now, recording)
            .await?;
    tx.commit().await?;
    Ok((head, count))
}

/// The task plan executions of `state` that are active.
fn active_plans(state: &State) -> Vec<HierObjectId> {
    state
        .plans
        .iter()
        .filter(|plan| plan.record.status == ExecutionStatus::Active)
        .map(|plan| plan.record.uid.clone())
        .collect()
}

/// Lets the notified exit at `index` of the record `uid` of the execution
/// end its item, unless the record has ended since.
async fn notified_exit(
    tx: &mut Unit<'_>,
    (execution_id, uid): (Uuid, &HierObjectId),
    index: usize,
    attribution: Attribution,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<Vec<TaskExecution>, ExecutorError> {
    let current = tx.state(execution_id, recording.keys()).await?;
    let Some(fresh) = current.record(execution::uuid(uid)?) else {
        return Ok(Vec::new());
    };
    let gone = match &fresh {
        Record::Group(group, _) => ended(&group.state)?,
        Record::Task(task) => ended(&task.state)?,
        Record::Plan(..) => false,
    };
    if gone {
        return Ok(Vec::new());
    }
    exit_item(
        tx,
        &current,
        &fresh,
        index,
        None,
        (attribution, None),
        now,
        recording,
    )
    .await
}

/// Lets the engine do once what a suspension of `execution_id` held back,
/// now that it is active again, and returns how many tasks moved: each
/// reached task whose gate is open is enabled, each open group takes its
/// aggregate state and reaches its next member, and each deferred
/// `until_condition` is evaluated (PROC 2.0.0 draft, "Aggregate state",
/// Suspending an execution).
///
/// # Errors
///
/// As [`reevaluate`].
pub(crate) async fn wake<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    execution_id: Uuid,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<usize, ExecutorError> {
    let state = tx.state(execution_id, recording.keys()).await?;
    let mut plans = Vec::new();
    for plan in &state.plans {
        if matches!(
            plan.record.status,
            ExecutionStatus::Active | ExecutionStatus::Suspended
        ) {
            plans.push(plan.record.uid.clone());
        }
    }
    let mut groups = Vec::new();
    for (group, _) in state.groups() {
        if !ended(&group.state)? {
            groups.push((group.uid.clone(), group.plan_execution.clone()));
        }
    }
    let mut moved = Vec::new();
    for plan in &plans {
        moved.extend(regate(tx, execution_id, plan, now, recording).await?);
    }
    for (group, plan_execution) in &groups {
        moved.extend(
            crate::advance::after(
                tx,
                cdr,
                execution_id,
                Place {
                    plan_execution,
                    parent: Some(group),
                },
                now,
                recording,
            )
            .await?,
        );
    }
    moved.extend(
        Box::pin(crate::choice::settle_open(
            tx,
            cdr,
            execution_id,
            now,
            recording,
        ))
        .await?,
    );
    let count =
        crate::executor::task::after_moves(tx, cdr, execution_id, moved, now, recording).await?;
    let more = Box::pin(reevaluate(tx, cdr, execution_id, None, now, recording)).await?;
    Ok(count.saturating_add(more))
}
