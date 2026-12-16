// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The end of an execution, the retry of a task and the replacement of an
//! execution, each in one transaction.
//!
//! PROC 2.0.0 draft, "Ending an execution" and the `retry` and
//! `replace_execution` operations.

use super::{Classify, ExecutorError, leave_scopes, minter, open_tasks};

use ferrotask_engine::execution::{
    self as execution_ops, Act, Concept, Ending, Loaded, Replace as ExecutionReplace,
    Retry as ExecutionRetry,
};
use ferrotask_engine::phase::Supplied;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use sqlx::PgPool;
use uuid::Uuid;

use crate::deployment::Deployed;
use crate::execution::replace::Replacement;
use crate::execution::{self, Change, ExecutionError, Write};
use crate::history::{self};
use crate::seal::random_id;
use crate::transition::Recording;
use crate::unit::Unit;

/// Retries the terminal task execution `task` as a new execution of its
/// item, and returns the new execution's uid (PROC 2.0.0 draft, "Retry";
/// rule E5).
///
/// The old execution keeps its state, and the new one takes the next execution number of the item in
/// its plan execution, with `retry_of` naming the old one. Both stay in
/// the history.
///
/// # Errors
///
/// Returns [`ExecutorError::NotATask`] for an item execution that is no
/// task, [`ExecutorError::Conflict`] when its row version is not
/// `expected`, [`ExecutorError::Retry`] for a retry the draft refuses, and
/// another [`ExecutorError`] when a read or write fails.
pub async fn retry(
    pool: &PgPool,
    task: Uuid,
    expected: i64,
    act: Act<'_>,
    recording: Recording<'_>,
) -> Result<Uuid, ExecutorError> {
    let key = recording.subject;
    let mut tx = pool.begin().await?;
    let stored = execution::item(&mut tx, task, key).await?;
    let ItemExecution::TaskExecution(old) = &stored.record else {
        return Err(ExecutorError::NotATask);
    };
    if stored.row_version != expected {
        return Err(ExecutorError::Conflict { expected });
    }
    let place = crate::recreate::retry_place(&mut tx, stored.execution_id, old, key).await?;
    let new_id = random_id().map_err(ExecutorError::Mint)?;
    let retried = execution_ops::retry(&ExecutionRetry {
        old,
        execution: &place.status,
        enclosing: place.enclosing,
        attempt: place.attempt,
        number: place.number,
        uid: new_id.into(),
        act,
    })?;
    let record = ItemExecution::from(retried.execution);
    execution::write(
        &mut tx,
        stored.execution_id,
        &Change {
            items: vec![Write::New(&record)],
            ..Change::default()
        },
        vec![retried.event],
        recording,
    )
    .await?;
    tx.commit().await?;
    Ok(new_id)
}

/// Ends the running execution `execution_id` by `cancel_execution` or
/// `abandon_execution` (PROC 2.0.0 draft, "Ending an execution").
///
/// The execution and its open plans take `cancelled` or `abandoned`, each
/// open task ends as the draft gives (a person's started task under a
/// `HOLD`), and every open scope of the execution is left with the timers
/// and subscriptions armed in it.
///
/// # Errors
///
/// Returns [`ExecutorError::NotAnEnd`] for `replace_execution`, which
/// [`replace`] runs, [`ExecutorError::End`] for an execution that has
/// ended, and another [`ExecutorError`] when a read or write fails.
pub async fn end(
    pool: &PgPool,
    execution_id: Uuid,
    ending: &Ending,
    classify: Classify<'_>,
    act: Act<'_>,
    recording: Recording<'_>,
) -> Result<i64, ExecutorError> {
    if matches!(ending, Ending::Replace(_)) {
        return Err(ExecutorError::NotAnEnd);
    }
    let key = recording.subject;
    let mut tx = pool.begin().await?;
    let state = Unit::new(&mut tx).state(execution_id, key).await?;
    let open = open_tasks(&state, classify)?;
    let mut mint = minter()?;
    let ended = execution_ops::end(
        &state.work_plan.record,
        &state.plan_records(),
        &open,
        ending,
        &act,
        &mut mint,
    )?;
    let tasks: Vec<ItemExecution> = ended
        .tasks
        .iter()
        .cloned()
        .map(ItemExecution::from)
        .collect();
    for hold in &ended.holds {
        crate::moves::insert_hold(&mut tx, execution_id, hold)
            .await
            .map_err(|error| ExecutionError::Hold(Box::new(error)))?;
    }
    let events = ended.events.clone();
    let back = history::from_end(&events, |event| {
        history::moves_status_of(event, execution_id)
    })?;
    let change = state.change(&ended.execution, &ended.plans, &tasks);
    let head = execution::write(&mut tx, execution_id, &change, events, recording).await?;
    leave_scopes(&mut tx, execution_id, head.seq).await?;
    tx.commit().await?;
    Ok(head.seq.saturating_sub(back))
}

/// A `replace_execution` of a running execution by one of a newer version
/// of its definition.
#[derive(Debug, Clone)]
pub struct Replacing<'a> {
    /// The running execution.
    pub execution: Uuid,
    /// The newer definition version.
    pub definition: &'a WorkPlan,
    /// The parameter values the new execution starts with.
    pub parameters: &'a [Supplied],
    /// Its content hash.
    pub artefact: &'a [u8; 32],
    /// Whether it is loaded in `published` or `release_candidate`.
    pub loaded: Loaded,
    /// Whether it is of the old definition's concept.
    pub concept: Concept,
    /// The definition versions it resolved.
    pub manifest: Option<Vec<DefinitionId>>,
    /// The decision module versions it resolved.
    pub modules: Option<Vec<ModuleId>>,
    /// The deployment of the newer definition version it is created through.
    pub deployed: &'a Deployed,
    /// Who replaces it, when and why.
    pub act: Act<'a>,
}

/// Replaces a running execution with a new one for a newer version of its
/// definition (PROC 2.0.0 draft, "Running executions and new definition
/// versions"; rule E16), and returns the new execution's id.
///
/// The old execution ends abandoned as [`end`] ends it, naming the new one
/// in `replaced_by`, and every open scope of it is left. The new one is
/// created `planned` for the same subject, naming the old one in
/// `replaces`; each history names the other. A definition the store holds
/// is loaded; [`crate::execution::replace::replace`] refuses one that is no newer
/// version of the old one's.
///
/// # Errors
///
/// Returns [`ExecutorError::Replace`] for a replacement the draft refuses,
/// and another [`ExecutorError`] when a read or write fails, among them
/// an artefact that is not approved or is no newer version.
pub async fn replace(
    pool: &PgPool,
    replacing: Replacing<'_>,
    classify: Classify<'_>,
    recording: Recording<'_>,
) -> Result<Uuid, ExecutorError> {
    let key = recording.subject;
    let mut tx = pool.begin().await?;
    let state = Unit::new(&mut tx).state(replacing.execution, key).await?;
    let open = open_tasks(&state, classify)?;
    let new_id = random_id().map_err(ExecutorError::Mint)?;
    let plans = state.plan_records();
    let mut mint = minter()?;
    let replaced = execution_ops::replace(
        &ExecutionReplace {
            old: &state.work_plan.record,
            plans: &plans,
            tasks: &open,
            definition: replacing.definition,
            parameters: replacing.parameters,
            loaded: replacing.loaded,
            concept: replacing.concept,
            manifest: replacing.manifest,
            modules: replacing.modules,
            uid: new_id.into(),
            history_head: new_id.into(),
            act: replacing.act,
        },
        &mut mint,
    )?;
    let tasks: Vec<ItemExecution> = replaced
        .old
        .tasks
        .iter()
        .cloned()
        .map(ItemExecution::from)
        .collect();
    let head = execution::replace::replace(
        &mut tx,
        Replacement {
            artefact: replacing.artefact,
            old: state.change(&replaced.old.execution, &replaced.old.plans, &tasks),
            holds: &replaced.old.holds,
            old_events: replaced.old.events.clone(),
            new: &replaced.new,
            new_events: replaced.created,
            new_values: &replaced.values,
            deployed: replacing.deployed,
        },
        recording,
    )
    .await?;
    leave_scopes(&mut tx, replacing.execution, head.seq).await?;
    tx.commit().await?;
    Ok(new_id)
}
