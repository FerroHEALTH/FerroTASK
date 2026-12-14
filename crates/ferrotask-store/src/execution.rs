// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution records of the PROC 2.0.0 draft, each its own row.
//!
//! They are `WORK_PLAN_EXECUTION`, `TASK_PLAN_EXECUTION` and the
//! `GROUP_EXECUTION` and `TASK_EXECUTION` item executions, naming one
//! another by uid ("Execution records", `docs/architecture.md` sections 7.2
//! and 8.1).
//!
//! [`create`] stores a new work plan execution with its first events, and
//! [`write()`] stores what one operation of [`ferrotask_engine::phase`] or
//! [`ferrotask_engine::execution`] returns: the records it creates or
//! changes and their events, in one transaction. Every write is recorded:
//! a record created has its creation event, a status or state changed has
//! the event of that move, and every such event names a record of the
//! write (the draft's rule H1). Each changed record is written under the
//! row version it was read with, so a concurrent change is refused with
//! [`ExecutionError::Conflict`].
//!
//! Each record has its scope (`docs/architecture.md` section 7.5): a write
//! that creates a record opens its scope inside the scope of the record
//! that encloses it, and a write that moves a record into an ended status
//! or state leaves its scope, which disarms every timer and subscription
//! armed in it and in every scope inside it, in the write's transaction
//! (PROC 2.0.0 draft, "Timing and events", Arming).
//!
//! A record that names a patient is kept whole as its canonical JSON
//! sealed under the patient's key (section 8.5): an individual's work plan
//! execution, and an item execution with a `focus`, an `ehr_id` or entries.
//! Any other is kept in the clear. Beside it are the columns the store
//! reads, written from the record. `WORK_PLAN_EXECUTION.history_head` is
//! read from the history's segments, since it is always the segment that
//! holds the newest event (the draft's rule 5). No specification governs
//! the store: our own design.

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::history::Pending;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::artefact::{ArtefactError, Use, admit};
use crate::history::{Head, HistoryError};
use crate::keys::Keys;
use crate::scope::{self, NewScope, ScopeError, ScopeKind};
use crate::seal::{SealError, SubjectKey};
use crate::transition::Recording;

mod append;
mod codec;
mod expected;
pub(crate) mod head;
mod item;
pub mod replace;
mod write;

use codec::{Raw, decode, encode};
use expected::Expected;
use head::item_head;
use write::{Scoping, VALUE_COLUMN, ended, update_work_plan, write_plan, write_value};

/// The sealed column of a work plan execution's record.
const WORK_PLAN_COLUMN: &str = "work_plan_execution.record_sealed";
/// The sealed column of an item execution's record.
const ITEM_COLUMN: &str = "item_execution.record_sealed";

/// A record as stored, with the row version a later write compares.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored<T> {
    /// The work plan execution the record belongs to.
    pub execution_id: Uuid,
    /// The record.
    pub record: T,
    /// The row version.
    pub row_version: i64,
}

/// One record a [`write()`] stores: a new one, or a change of one read at
/// `row_version`.
#[derive(Debug, PartialEq)]
pub enum Write<'a, T> {
    /// A record the operation created.
    New(&'a T),
    /// A record the operation changed, read at `row_version`.
    Changed {
        /// The record as it becomes.
        record: &'a T,
        /// The row version it was read with.
        row_version: i64,
    },
}

impl<T> Clone for Write<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Write<'_, T> {}

/// What one operation changes in one work plan execution.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Change<'a> {
    /// The work plan execution as it becomes, read at the row version.
    pub work_plan: Option<(&'a WorkPlanExecution, i64)>,
    /// The task plan executions created or changed.
    pub plans: Vec<Write<'a, TaskPlanExecution>>,
    /// The item executions created or changed.
    pub items: Vec<Write<'a, ItemExecution>>,
    /// The context values set, each replacing the variable's value in its scope.
    pub values: Vec<&'a ContextValue>,
}

/// An execution record write or read that failed; the caller's
/// transaction then commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExecutionError {
    /// The definition version is not admitted for a new execution.
    #[error("the definition is not admitted for a new execution")]
    Artefact(#[from] ArtefactError),
    /// The store holds no such record.
    #[error("the store holds no such execution record")]
    Unknown,
    /// A uid is no UUID, the form every record this store keeps is named by.
    #[error("the uid {uid:?} is no UUID")]
    Uid {
        /// The uid.
        uid: String,
        /// Why it does not parse.
        #[source]
        source: uuid::Error,
    },
    /// A record belongs to another work plan execution than the write's.
    #[error("a record belongs to another work plan execution")]
    Foreign,
    /// The work plan execution has ended in the status given.
    #[error("the execution has ended as {0:?}")]
    Ended(String),
    /// A new work plan execution is not `planned`.
    #[error("a new work plan execution is {}, not planned", .0.as_str())]
    NotPlanned(ExecutionStatus),
    /// A record names a patient and no key was given to seal or open it,
    /// or the key is not the one it is sealed under.
    #[error("the record names a patient and the subject's key is not given")]
    Unsealed,
    /// A record could not be sealed or opened.
    #[error("the record could not be sealed or opened")]
    Seal(#[from] SealError),
    /// A patient's subject key could not be opened or made.
    #[error("a patient's subject key could not be opened or made")]
    Subject(#[from] crate::subject::SubjectError),
    /// A record could not be encoded or decoded.
    #[error("the record's JSON is not readable")]
    Json(#[from] serde_json::Error),
    /// A stored record disagrees with the columns beside it.
    #[error("a stored record disagrees with its columns")]
    Inconsistent,
    /// The write has no event.
    #[error("the write has no history event")]
    Unrecorded,
    /// A record created or moved has no event recording it, or an event
    /// records a record or a move the write does not hold (rule H1).
    #[error("the write's events do not record its records")]
    Mismatch,
    /// Another transaction changed a record first.
    #[error("an execution record changed under the write")]
    Conflict,
    /// A replacement's two executions or their events do not name each
    /// other, or name another subject (rule E16).
    #[error("the replacement's executions do not name each other")]
    Replacement,
    /// A replacement's definition is no new version of the old one's: a
    /// different Task Planning artefact under the same declared id.
    #[error("the definition is no new version of the execution's definition")]
    NotANewVersion,
    /// A hold of a replacement could not be stored.
    #[error("a hold of the replacement was not stored")]
    Hold(#[source] Box<crate::moves::MoveError>),
    /// A history append failed.
    #[error("the write's history record was not written")]
    History(#[from] HistoryError),
    /// A record's scope could not be opened or left.
    #[error("a record's scope could not be opened or left")]
    Scope(#[from] ScopeError),
    /// A statement failed.
    #[error("an execution statement failed")]
    Store(#[from] sqlx::Error),
}

/// Returns the UUID a record's uid holds.
///
/// # Errors
///
/// Returns [`ExecutionError::Uid`] for a uid that is no UUID.
pub fn uuid(uid: &HierObjectId) -> Result<Uuid, ExecutionError> {
    uid.value().parse().map_err(|source| ExecutionError::Uid {
        uid: uid.value().to_owned(),
        source,
    })
}

/// Stores a new work plan execution of the definition version `artefact`
/// with its first `events` inside `tx`, once the version is admitted for a
/// new execution.
///
/// The execution is `planned`, and its events open with its
/// creation event. An individual's record is sealed
/// under `recording.subject`.
///
/// # Errors
///
/// Returns [`ExecutionError::Artefact`] for a version that is not
/// admitted, [`ExecutionError::NotPlanned`] for a record in another status,
/// [`ExecutionError::Unsealed`] for an individual with no key,
/// [`ExecutionError::Mismatch`] or [`ExecutionError::Unrecorded`] when the
/// events do not record the creation, and another [`ExecutionError`] when a
/// statement fails.
pub async fn create(
    tx: &mut PgConnection,
    artefact: &[u8; 32],
    record: &WorkPlanExecution,
    events: Vec<Pending>,
    recording: Recording<'_>,
) -> Result<Head, ExecutionError> {
    admit(tx, artefact, Use::NewExecution).await?;
    if record.status != ExecutionStatus::Planned {
        return Err(ExecutionError::NotPlanned(record.status.clone()));
    }
    let id = uuid(&record.uid)?;
    let individual = record.subject_kind == SubjectKind::Individual;
    let encoded = encode(record, individual, WORK_PLAN_COLUMN, id, recording.subject)?;
    let replaces = record.replaces.as_ref().map(uuid).transpose()?;
    let subject = crate::worklist::subject_index(record, encoded.key_id.and(recording.subject))?;
    sqlx::query(
        "INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, \
         replaces, key_id, record, record_sealed, seal_algorithm, definition_id, subject_index, \
         subject_index_algorithm) \
         VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb, $8, $9, $10, $11, $12)",
    )
    .bind(id)
    .bind(artefact.as_slice())
    .bind(record.subject_kind.as_str())
    .bind(record.status.as_str())
    .bind(replaces)
    .bind(encoded.key_id)
    .bind(encoded.clear)
    .bind(encoded.sealed)
    .bind(encoded.seal_algorithm)
    .bind(&record.definition.value)
    .bind(subject.index.as_ref().map(<[u8; 32]>::as_slice))
    .bind(subject.algorithm)
    .execute(&mut *tx)
    .await?;
    let mut expected = Expected::default();
    expected.stores(record, true)?;
    let head = append::append(tx, id, recording, events, &expected).await?;
    scope::open(
        tx,
        &NewScope {
            execution_id: id,
            kind: ScopeKind::WorkPlan,
            record: id,
            branch: None,
            enclosing: None,
        },
    )
    .await?;
    Ok(head)
}

/// Stores `change` with its `events` inside `tx`: the records of one
/// operation on the work plan execution `execution_id`.
///
/// Each new record is inserted; each changed one is updated under the row
/// version it was read with. A record that names a patient is sealed under
/// `recording.subject`.
///
/// # Errors
///
/// Returns [`ExecutionError::Unrecorded`] for no event,
/// [`ExecutionError::Mismatch`] when the events do not record the records,
/// [`ExecutionError::Foreign`] for a record of another execution,
/// [`ExecutionError::Conflict`] when a record changed under the write,
/// [`ExecutionError::Unknown`] for a changed record the store does not
/// hold, and another [`ExecutionError`] when a statement fails.
pub async fn write(
    tx: &mut PgConnection,
    execution_id: Uuid,
    change: &Change<'_>,
    events: Vec<Pending>,
    recording: Recording<'_>,
) -> Result<Head, ExecutionError> {
    let mut expected = Expected::default();
    let mut scoping = Scoping::default();
    if let Some((record, row_version)) = change.work_plan {
        update_work_plan(
            tx,
            execution_id,
            record,
            row_version,
            recording,
            &mut expected,
        )
        .await?;
    }
    for plan in &change.plans {
        write_plan(tx, execution_id, *plan, &mut expected, &mut scoping).await?;
    }
    for item in &change.items {
        item::write_item(
            tx,
            execution_id,
            *item,
            recording,
            &mut expected,
            &mut scoping,
        )
        .await?;
    }
    for value in &change.values {
        write_value(tx, execution_id, value, recording, &mut expected).await?;
    }
    scoping.ends.extend(
        expected
            .moved
            .iter()
            .filter(|moved| ended(&moved.2))
            .map(|moved| moved.0),
    );
    crate::dispatch::owe_cancellations(tx, &events).await?;
    let head = append::append(tx, execution_id, recording, events, &expected).await?;
    let ended = scoping.ends.clone();
    scoping.apply(tx, execution_id, head.seq).await?;
    crate::dispatch::close_ended(tx, &ended).await?;
    Ok(head)
}

/// The columns of a context value row.
type ValueRow = (
    String,
    Option<Uuid>,
    String,
    Option<String>,
    Option<Vec<u8>>,
    Option<Uuid>,
    Option<String>,
);

/// Reads the context values of `execution_id`, opening sealed ones with
/// `key`, in variable and scope order.
///
/// # Errors
///
/// Returns [`ExecutionError::Unsealed`] for a sealed value and no or another
/// key, [`ExecutionError::Inconsistent`] when a value disagrees with its
/// columns, and another [`ExecutionError`] when a read fails.
pub async fn values(
    conn: &mut PgConnection,
    execution_id: Uuid,
    key: Option<&SubjectKey>,
) -> Result<Vec<ContextValue>, ExecutionError> {
    let rows: Vec<ValueRow> = sqlx::query_as(
        "SELECT variable, scope, value_state, record::text, record_sealed, key_id, seal_algorithm \
             FROM context_value WHERE execution_id = $1 ORDER BY variable, scope NULLS FIRST",
    )
    .bind(execution_id)
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter()
        .map(
            |(variable, scope, state, clear, sealed, key_id, seal_algorithm)| {
                let value: ContextValue = decode(
                    Raw {
                        clear,
                        sealed,
                        key_id,
                        seal_algorithm,
                    },
                    &format!("{VALUE_COLUMN}/{variable}"),
                    scope.unwrap_or(execution_id),
                    key,
                )?;
                if value.variable != variable || value.state.as_str() != state {
                    return Err(ExecutionError::Inconsistent);
                }
                Ok(value)
            },
        )
        .collect()
}

/// Reads the work plan execution `execution_id`, opening a sealed record
/// with `key`, with its `history_head` the segment that holds its newest
/// event.
///
/// # Errors
///
/// Returns [`ExecutionError::Unknown`] for no such execution,
/// [`ExecutionError::Unsealed`] for a sealed record and no or another key,
/// [`ExecutionError::Inconsistent`] when the record disagrees with its
/// columns, and another [`ExecutionError`] when a read fails.
pub async fn work_plan(
    conn: &mut PgConnection,
    execution_id: Uuid,
    key: Option<&SubjectKey>,
) -> Result<Stored<WorkPlanExecution>, ExecutionError> {
    let row: Option<WorkPlanRow> = sqlx::query_as(
        "SELECT status, record::text, record_sealed, key_id, seal_algorithm, row_version, \
         (SELECT segment_id FROM history_segment WHERE instance_id = $1 \
          ORDER BY first_seq DESC LIMIT 1) \
         FROM work_plan_execution WHERE execution_id = $1",
    )
    .bind(execution_id)
    .fetch_optional(&mut *conn)
    .await?;
    work_plan_from_row(execution_id, row.ok_or(ExecutionError::Unknown)?, key)
}

/// Opens the work plan execution row `row` of `execution_id` with `key`,
/// with its `history_head` the segment the row names.
pub(crate) fn work_plan_from_row(
    execution_id: Uuid,
    row: WorkPlanRow,
    key: Option<&SubjectKey>,
) -> Result<Stored<WorkPlanExecution>, ExecutionError> {
    let (status, clear, sealed, key_id, seal_algorithm, row_version, head) = row;
    let mut record: WorkPlanExecution = decode(
        Raw {
            clear,
            sealed,
            key_id,
            seal_algorithm,
        },
        WORK_PLAN_COLUMN,
        execution_id,
        key,
    )?;
    if record.status.as_str() != status || uuid(&record.uid)? != execution_id {
        return Err(ExecutionError::Inconsistent);
    }
    record.history_head = head.ok_or(ExecutionError::Inconsistent)?.into();
    Ok(Stored {
        execution_id,
        record,
        row_version,
    })
}

/// Reads the task plan executions of `execution_id`, in plan and execution
/// number order.
///
/// # Errors
///
/// Returns [`ExecutionError::Inconsistent`] when a record disagrees with
/// its columns, and another [`ExecutionError`] when a read fails.
pub async fn plans(
    conn: &mut PgConnection,
    execution_id: Uuid,
) -> Result<Vec<Stored<TaskPlanExecution>>, ExecutionError> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT status, record::text, row_version FROM task_plan_execution \
         WHERE execution_id = $1 ORDER BY plan_id COLLATE \"C\", execution_number",
    )
    .bind(execution_id)
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter()
        .map(|(status, record, row_version)| {
            let record: TaskPlanExecution = serde_json::from_str(&record)?;
            if record.status.as_str() != status {
                return Err(ExecutionError::Inconsistent);
            }
            Ok(Stored {
                execution_id,
                record,
                row_version,
            })
        })
        .collect()
}

/// Reads the task plan execution `plan_execution_id`, `None` when there is
/// none.
///
/// # Errors
///
/// Returns [`ExecutionError::Inconsistent`] when its record disagrees with
/// its columns, and another [`ExecutionError`] when a read fails.
pub async fn plan(
    conn: &mut PgConnection,
    plan_execution_id: Uuid,
) -> Result<Option<Stored<TaskPlanExecution>>, ExecutionError> {
    let row: Option<(Uuid, String, String, i64)> = sqlx::query_as(
        "SELECT execution_id, status, record::text, row_version FROM task_plan_execution \
         WHERE plan_execution_id = $1",
    )
    .bind(plan_execution_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((execution_id, status, record, row_version)) = row else {
        return Ok(None);
    };
    let record: TaskPlanExecution = serde_json::from_str(&record)?;
    if record.status.as_str() != status {
        return Err(ExecutionError::Inconsistent);
    }
    Ok(Some(Stored {
        execution_id,
        record,
        row_version,
    }))
}

/// One work plan execution as [`listed`] names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listed {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The subject key its record is sealed under; `None` for a group
    /// subject's.
    pub key_id: Option<Uuid>,
}

/// Names every work plan execution, oldest first, whose status is one of
/// `statuses`, or of any status when `statuses` is `None`.
///
/// # Errors
///
/// Returns [`ExecutionError::Store`] when the read fails.
pub async fn listed(
    conn: &mut PgConnection,
    statuses: Option<&[String]>,
) -> Result<Vec<Listed>, ExecutionError> {
    let rows: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT execution_id, key_id FROM work_plan_execution \
         WHERE $1::text[] IS NULL OR status = ANY($1) \
         ORDER BY created_at, execution_id",
    )
    .bind(statuses)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(execution_id, key_id)| Listed {
            execution_id,
            key_id,
        })
        .collect())
}

/// The columns of a work plan execution row.
pub(crate) type WorkPlanRow = (
    String,
    Option<String>,
    Option<Vec<u8>>,
    Option<Uuid>,
    Option<String>,
    i64,
    Option<Uuid>,
);

/// The columns of an item execution row.
pub(crate) type ItemRow = (
    Uuid,
    Uuid,
    String,
    Option<String>,
    Option<Vec<u8>>,
    Option<Uuid>,
    Option<String>,
    i64,
);

pub(crate) const ITEM_COLUMNS: &str = "item_execution_id, execution_id, state, record::text, record_sealed, \
     key_id, seal_algorithm, row_version";

pub(crate) fn item_from_row(
    row: ItemRow,
    key: Option<&SubjectKey>,
) -> Result<Stored<ItemExecution>, ExecutionError> {
    let (id, execution_id, state, clear, sealed, key_id, seal_algorithm, row_version) = row;
    let record: ItemExecution = decode(
        Raw {
            clear,
            sealed,
            key_id,
            seal_algorithm,
        },
        ITEM_COLUMN,
        id,
        key,
    )?;
    let head = item_head(&record);
    if head.state.as_str() != state || uuid(head.uid)? != id {
        return Err(ExecutionError::Inconsistent);
    }
    Ok(Stored {
        execution_id,
        record,
        row_version,
    })
}

/// Reads the item execution `item_execution_id`, opening a sealed record
/// with `key`.
///
/// # Errors
///
/// Returns [`ExecutionError::Unknown`] for no such item execution,
/// [`ExecutionError::Unsealed`] for a sealed record and no or another key,
/// [`ExecutionError::Inconsistent`] when the record disagrees with its
/// columns, and another [`ExecutionError`] when a read fails.
pub async fn item(
    conn: &mut PgConnection,
    item_execution_id: Uuid,
    keys: impl Into<Keys<'_>>,
) -> Result<Stored<ItemExecution>, ExecutionError> {
    let row: Option<ItemRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM item_execution WHERE item_execution_id = $1"
    )))
    .bind(item_execution_id)
    .fetch_optional(&mut *conn)
    .await?;
    let row = row.ok_or(ExecutionError::Unknown)?;
    let (key_id, opened) = (row.5, keys.into().open(conn, row.5.into_iter()).await?);
    item_from_row(row, opened.get(key_id))
}

/// Reads the item executions of `execution_id`, in plan execution, item
/// and execution number order, opening sealed records with `key`.
///
/// # Errors
///
/// Returns [`ExecutionError::Unsealed`] for a sealed record and no or
/// another key, [`ExecutionError::Inconsistent`] when a record disagrees
/// with its columns, and another [`ExecutionError`] when a read fails.
pub async fn items(
    conn: &mut PgConnection,
    execution_id: Uuid,
    keys: impl Into<Keys<'_>>,
) -> Result<Vec<Stored<ItemExecution>>, ExecutionError> {
    let rows = item_rows(conn, execution_id).await?;
    opened_items(conn, rows, keys.into()).await
}

/// The item executions of `rows`, a sealed one opened under `keys`.
async fn opened_items(
    conn: &mut PgConnection,
    rows: Vec<ItemRow>,
    keys: Keys<'_>,
) -> Result<Vec<Stored<ItemExecution>>, ExecutionError> {
    let opened = keys.open(conn, rows.iter().filter_map(|row| row.5)).await?;
    rows.into_iter()
        .map(|row| {
            let key_id = row.5;
            item_from_row(row, opened.get(key_id))
        })
        .collect()
}

/// Reads the group executions of `execution_id`, opening a sealed one
/// under `keys`; no task row is read or decoded.
///
/// # Errors
///
/// As [`items`].
pub async fn groups(
    conn: &mut PgConnection,
    execution_id: Uuid,
    keys: impl Into<Keys<'_>>,
) -> Result<Vec<Stored<ItemExecution>>, ExecutionError> {
    let rows: Vec<ItemRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM item_execution WHERE execution_id = $1 AND is_group \
         ORDER BY plan_execution_id, item_id COLLATE \"C\", execution_number"
    )))
    .bind(execution_id)
    .fetch_all(&mut *conn)
    .await?;
    opened_items(conn, rows, keys.into()).await
}

/// The item execution rows of `execution_id`, in plan execution, item
/// and execution number order.
async fn item_rows(
    conn: &mut PgConnection,
    execution_id: Uuid,
) -> Result<Vec<ItemRow>, ExecutionError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM item_execution WHERE execution_id = $1 \
         ORDER BY plan_execution_id, item_id COLLATE \"C\", execution_number"
    )))
    .bind(execution_id)
    .fetch_all(&mut *conn)
    .await?)
}

/// Returns the keys the records of `execution_id` are sealed under.
///
/// They are the work plan execution's, `None` when it is in the clear, and
/// each item execution's.
///
/// # Errors
///
/// Returns [`ExecutionError::Unknown`] for no such execution and
/// [`ExecutionError::Store`] when a read fails.
pub async fn sealing_keys(
    conn: &mut PgConnection,
    execution_id: Uuid,
) -> Result<(Option<Uuid>, BTreeSet<Uuid>), ExecutionError> {
    let own: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT key_id FROM work_plan_execution WHERE execution_id = $1")
            .bind(execution_id)
            .fetch_optional(&mut *conn)
            .await?;
    let own = own.ok_or(ExecutionError::Unknown)?;
    let items: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT key_id FROM item_execution \
         WHERE execution_id = $1 AND key_id IS NOT NULL ORDER BY key_id",
    )
    .bind(execution_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok((own, items.into_iter().collect()))
}

/// Returns the key the item execution `item_execution_id` opens under: its
/// own, else its work plan execution's, `None` when both are in the clear.
///
/// # Errors
///
/// Returns [`ExecutionError::Unknown`] for no such item execution and
/// [`ExecutionError::Store`] when the read fails.
pub async fn item_key(
    conn: &mut PgConnection,
    item_execution_id: Uuid,
) -> Result<Option<Uuid>, ExecutionError> {
    let found: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT coalesce(i.key_id, w.key_id) FROM item_execution i \
         JOIN work_plan_execution w ON w.execution_id = i.execution_id \
         WHERE i.item_execution_id = $1",
    )
    .bind(item_execution_id)
    .fetch_optional(conn)
    .await?;
    found.ok_or(ExecutionError::Unknown)
}

/// Reads the item executions of `execution_id` as [`items`] does, opening
/// each sealed record with the key of `keys` it is sealed under.
///
/// A record sealed under a key `keys` does not hold is left out.
///
/// # Errors
///
/// Returns [`ExecutionError::Inconsistent`] when a record disagrees with
/// its columns, and another [`ExecutionError`] when a read fails.
pub async fn items_opened(
    conn: &mut PgConnection,
    execution_id: Uuid,
    keys: &BTreeMap<Uuid, SubjectKey>,
) -> Result<Vec<Stored<ItemExecution>>, ExecutionError> {
    let rows = item_rows(conn, execution_id).await?;
    let mut opened = Vec::with_capacity(rows.len());
    for row in rows {
        // NOTE: docs/architecture.md section 11.1: a record whose patient the caller does not read is absent from its answer.
        let key = match row.5 {
            Some(key_id) => match keys.get(&key_id) {
                Some(key) => Some(key),
                None => continue,
            },
            None => None,
        };
        opened.push(item_from_row(row, key)?);
    }
    Ok(opened)
}
