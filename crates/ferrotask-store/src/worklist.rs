// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The open task executions `query_worklist` offers (PROC 2.0.0 draft,
//! "Worklist operations"; `docs/architecture.md` section 7.7).
//!
//! The worklist is a view over the runtime state and stores nothing of its
//! own. [`located`] names every work plan execution with an open task in
//! the states asked for, with the subject keys its records are sealed
//! under, so the caller can ask the CDR which of those EHRs its reader may
//! read before any record is opened. [`offering`] then reads one execution
//! with only the keys the caller passes: a task sealed under any other key
//! is left out unread, and an execution sealed under one is not read at
//! all. Each task comes with its definition, the task definitions it
//! refines, and the pending proposals and open holds that name it. No
//! specification governs the read: our own design.

use std::collections::BTreeMap;

use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use sqlx::PgPool;
use uuid::Uuid;

use crate::execution::{self, ExecutionError, ITEM_COLUMNS, ItemRow};
use crate::executor::ExecutorError;
use crate::rearm::RearmError;
use crate::seal::SubjectKey;

/// A worklist read that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorklistError {
    /// A record does not open or disagrees with its columns.
    #[error(transparent)]
    Execution(#[from] ExecutionError),
    /// The definition an execution runs does not read.
    #[error(transparent)]
    Definition(#[from] RearmError),
    /// A task definition an execution's definition refines does not read.
    #[error("a task definition does not read")]
    TaskDefinition(#[source] Box<ExecutorError>),
    /// A proposal or hold record does not read.
    #[error("a proposal or hold record does not read")]
    Json(#[source] serde_json::Error),
    /// A statement failed.
    #[error("a worklist statement failed")]
    Store(#[from] sqlx::Error),
}

/// A work plan execution with an open task in the states asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The subject key its record is sealed under, for an individual's
    /// execution.
    pub key_id: Option<Uuid>,
    /// The subject keys its open tasks' records are sealed under, sorted.
    pub task_keys: Vec<Uuid>,
}

/// The state names of `states`.
fn names(states: &[TaskState]) -> Vec<String> {
    states
        .iter()
        .map(|state| state.as_str().to_owned())
        .collect()
}

/// Returns every work plan execution with a task execution in one of
/// `states`, in execution id order, opening no record.
///
/// # Errors
///
/// Returns [`WorklistError::Store`] when the read fails.
pub async fn located(pool: &PgPool, states: &[TaskState]) -> Result<Vec<Located>, WorklistError> {
    let rows: Vec<(Uuid, Option<Uuid>, Vec<Uuid>)> = sqlx::query_as(
        "SELECT w.execution_id, w.key_id, \
           coalesce(array_agg(DISTINCT i.key_id ORDER BY i.key_id) \
             FILTER (WHERE i.key_id IS NOT NULL), '{}') \
         FROM item_execution i JOIN work_plan_execution w ON w.execution_id = i.execution_id \
         WHERE NOT i.is_group AND i.state = ANY($1) \
         GROUP BY w.execution_id, w.key_id ORDER BY w.execution_id",
    )
    .bind(names(states))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(execution_id, key_id, task_keys)| Located {
            execution_id,
            key_id,
            task_keys,
        })
        .collect())
}

/// One open task execution as the worklist reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenTask {
    /// The task execution.
    pub task: TaskExecution,
    /// Its row version.
    pub row_version: i64,
    /// The subject key its record is sealed under, if any.
    pub key_id: Option<Uuid>,
}

/// One work plan execution's open tasks with what their entries read.
#[derive(Debug, Clone, PartialEq)]
pub struct Offering {
    /// The work plan execution.
    pub execution: WorkPlanExecution,
    /// The definition it runs.
    pub definition: WorkPlan,
    /// The task definitions its tasks refine.
    pub task_definitions: Vec<TaskDefinition>,
    /// Its task executions in the states asked for whose records the keys
    /// given open, in uid order.
    pub tasks: Vec<OpenTask>,
    /// Its `PROPOSAL`s in `pending`.
    pub proposals: Vec<Proposal>,
    /// Its `HOLD`s in `open`.
    pub holds: Vec<Hold>,
}

/// Reads the work plan execution `execution_id` and its task executions in
/// one of `states`, opening sealed records only with `keys`, by key id.
///
/// Returns `None` when the execution's own record is sealed under a key
/// `keys` does not hold. A task sealed under such a key is left out.
///
/// # Errors
///
/// Returns [`WorklistError::Execution`] for no such execution or a record
/// that disagrees with its columns, [`WorklistError::Definition`] or
/// [`WorklistError::TaskDefinition`] for a definition that does not read,
/// [`WorklistError::Json`] for a proposal or hold that does not read, and
/// [`WorklistError::Store`] when a read fails.
pub async fn offering(
    pool: &PgPool,
    execution_id: Uuid,
    keys: &BTreeMap<Uuid, SubjectKey>,
    states: &[TaskState],
) -> Result<Option<Offering>, WorklistError> {
    let mut tx = pool.begin().await?;
    let key_id: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT key_id FROM work_plan_execution WHERE execution_id = $1")
            .bind(execution_id)
            .fetch_optional(&mut *tx)
            .await?;
    let key = match key_id.ok_or(ExecutionError::Unknown)? {
        None => None,
        Some(key_id) => match keys.get(&key_id) {
            Some(key) => Some(key),
            None => return Ok(None),
        },
    };
    let execution = execution::work_plan(&mut tx, execution_id, key)
        .await?
        .record;
    let definition = crate::rearm::definition(&mut tx, execution_id)
        .await?
        .as_ref()
        .clone();
    let task_definitions = crate::timing::task_definitions(&mut tx, &definition)
        .await
        .map_err(|error| WorklistError::TaskDefinition(Box::new(error)))?;
    let rows: Vec<ItemRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM item_execution \
         WHERE execution_id = $1 AND NOT is_group AND state = ANY($2) \
         ORDER BY item_execution_id"
    )))
    .bind(execution_id)
    .bind(names(states))
    .fetch_all(&mut *tx)
    .await?;
    let mut tasks = Vec::new();
    for row in rows {
        let key_id = row.5;
        let key = match key_id {
            None => None,
            Some(key_id) => match keys.get(&key_id) {
                Some(key) => Some(key),
                None => continue,
            },
        };
        let stored = execution::item_from_row(row, key)?;
        if let ItemExecution::TaskExecution(task) = stored.record {
            tasks.push(OpenTask {
                task: *task,
                row_version: stored.row_version,
                key_id,
            });
        }
    }
    let proposals = records(
        &mut tx,
        "SELECT record::text FROM proposal \
         WHERE execution_id = $1 AND proposal_state = 'pending' ORDER BY proposal_id",
        execution_id,
    )
    .await?;
    let holds = records(
        &mut tx,
        "SELECT record::text FROM hold \
         WHERE execution_id = $1 AND hold_state = 'open' ORDER BY hold_id",
        execution_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Some(Offering {
        execution,
        definition,
        task_definitions,
        tasks,
        proposals,
        holds,
    }))
}

/// Reads the records `query` selects for `execution_id`.
async fn records<T: serde::de::DeserializeOwned>(
    tx: &mut sqlx::PgConnection,
    query: &'static str,
    execution_id: Uuid,
) -> Result<Vec<T>, WorklistError> {
    let rows: Vec<String> = sqlx::query_scalar(query)
        .bind(execution_id)
        .fetch_all(&mut *tx)
        .await?;
    rows.iter()
        .map(|record| serde_json::from_str(record).map_err(WorklistError::Json))
        .collect()
}
