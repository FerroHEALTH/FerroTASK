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
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::artefact::{ArtefactError, Use, admit};
use crate::history::{self, EventTarget, Head, HistoryError};
use crate::scope::{self, NewScope, ScopeError, ScopeKind};
use crate::seal::{SEAL_ALGORITHM, SealError, SubjectKey};
use crate::transition::Recording;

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
    /// The context values set, each replacing the variable's value in its
    /// scope.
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

/// A record encoded for its row: clear, or sealed under a key.
struct Encoded {
    clear: Option<String>,
    sealed: Option<Vec<u8>>,
    key_id: Option<Uuid>,
    seal_algorithm: Option<&'static str>,
}

fn encode<T: serde::Serialize>(
    record: &T,
    sealed: bool,
    column: &str,
    id: Uuid,
    key: Option<&SubjectKey>,
) -> Result<Encoded, ExecutionError> {
    let json = serde_json::to_string(record)?;
    if !sealed {
        return Ok(Encoded {
            clear: Some(json),
            sealed: None,
            key_id: None,
            seal_algorithm: None,
        });
    }
    let key = key.ok_or(ExecutionError::Unsealed)?;
    Ok(Encoded {
        clear: None,
        sealed: Some(key.seal(&aad(column, id), json.as_bytes())?),
        key_id: Some(key.key_id()),
        seal_algorithm: Some(SEAL_ALGORITHM),
    })
}

/// The additional data of a sealed record: its column and its row's id, so
/// a sealed record opens only in the row it was written to.
fn aad(column: &str, id: Uuid) -> String {
    format!("{column}/{id}")
}

/// A record's row as read: clear, or sealed under a key.
struct Raw {
    clear: Option<String>,
    sealed: Option<Vec<u8>>,
    key_id: Option<Uuid>,
    seal_algorithm: Option<String>,
}

fn decode<T: serde::de::DeserializeOwned>(
    raw: Raw,
    column: &str,
    id: Uuid,
    key: Option<&SubjectKey>,
) -> Result<T, ExecutionError> {
    match (raw.clear, raw.sealed, raw.key_id, raw.seal_algorithm) {
        (Some(clear), None, None, None) => Ok(serde_json::from_str(&clear)?),
        (None, Some(sealed), Some(key_id), Some(algorithm)) => {
            let key = key
                .filter(|key| key.key_id() == key_id)
                .ok_or(ExecutionError::Unsealed)?;
            let clear = key.open(&aad(column, id), &algorithm, &sealed)?;
            Ok(serde_json::from_slice(&clear)?)
        }
        _ => Err(ExecutionError::Inconsistent),
    }
}

/// Whether an item execution names a patient: a `focus`, an `ehr_id`, or
/// entries a task committed or a dispatch target reported.
fn names_a_patient(item: &ItemExecution) -> bool {
    match item {
        ItemExecution::GroupExecution(group) => group.focus.is_some() || group.ehr_id.is_some(),
        ItemExecution::TaskExecution(task) => {
            task.focus.is_some()
                || task.ehr_id.is_some()
                || task.entries.is_some()
                || task.reported_entries.is_some()
        }
    }
}

/// The uid, plan execution, state and parent of an item execution.
struct ItemHead<'a> {
    uid: &'a HierObjectId,
    plan_execution: &'a HierObjectId,
    is_group: bool,
    item_id: &'a str,
    execution_number: i32,
    parent: Option<&'a HierObjectId>,
    retry_of: Option<&'a HierObjectId>,
    state: &'a TaskState,
}

fn item_head(item: &ItemExecution) -> ItemHead<'_> {
    match item {
        ItemExecution::GroupExecution(group) => ItemHead {
            uid: &group.uid,
            plan_execution: &group.plan_execution,
            is_group: true,
            item_id: &group.item_id,
            execution_number: group.execution_number,
            parent: group.parent.as_ref(),
            retry_of: group.retry_of.as_ref(),
            state: &group.state,
        },
        ItemExecution::TaskExecution(task) => ItemHead {
            uid: &task.uid,
            plan_execution: &task.plan_execution,
            is_group: false,
            item_id: &task.item_id,
            execution_number: task.execution_number,
            parent: task.parent.as_ref(),
            retry_of: task.retry_of.as_ref(),
            state: &task.state,
        },
    }
}

/// Stores a new work plan execution of the definition version `artefact`
/// with its first `events` inside `tx`, once the version is admitted for a
/// new execution.
///
/// The execution is `planned`, and its events open with its
/// `WORK_PLAN_EXECUTION_CREATED_EVENT`. An individual's record is sealed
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
    expected.created.push(id);
    let head = append(tx, id, recording, events, &mut expected).await?;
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
        write_item(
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
    let head = append(tx, execution_id, recording, events, &mut expected).await?;
    let ended = scoping.ends.clone();
    scoping.apply(tx, execution_id, head.seq).await?;
    crate::dispatch::close_ended(tx, &ended).await?;
    Ok(head)
}

/// Whether a record in the status or state `name` has ended, so its scope
/// is left.
fn ended(name: &str) -> bool {
    crate::erasure::ENDED.contains(&name)
}

/// A scope a write opens: the record's, inside its enclosing record's.
struct Opening {
    record: Uuid,
    kind: ScopeKind,
    enclosing: Uuid,
}

/// The scopes one write opens and the records whose scopes it leaves.
#[derive(Default)]
struct Scoping {
    opens: Vec<Opening>,
    ends: Vec<Uuid>,
}

impl Scoping {
    /// Opens every new record's scope, each once its enclosing record's
    /// scope is open, then leaves the live scope of every record that
    /// ended, under the history sequence `seq`.
    async fn apply(
        mut self,
        tx: &mut PgConnection,
        execution_id: Uuid,
        seq: i64,
    ) -> Result<(), ExecutionError> {
        while !self.opens.is_empty() {
            let mut waiting = Vec::new();
            let before = self.opens.len();
            for opening in std::mem::take(&mut self.opens) {
                match scope::live_of(tx, execution_id, opening.enclosing).await? {
                    Some(enclosing) => {
                        scope::open(
                            tx,
                            &NewScope {
                                execution_id,
                                kind: opening.kind,
                                record: opening.record,
                                branch: None,
                                enclosing: Some(enclosing.id),
                            },
                        )
                        .await?;
                    }
                    None => waiting.push(opening),
                }
            }
            if waiting.len() == before {
                return Err(ExecutionError::Scope(ScopeError::Left));
            }
            self.opens = waiting;
        }
        for record in self.ends {
            if let Some(live) = scope::live_of(tx, execution_id, record).await? {
                scope::leave(tx, live.id, live.row_version, seq).await?;
            }
        }
        Ok(())
    }
}

async fn update_work_plan(
    tx: &mut PgConnection,
    execution_id: Uuid,
    record: &WorkPlanExecution,
    row_version: i64,
    recording: Recording<'_>,
    expected: &mut Expected,
) -> Result<(), ExecutionError> {
    let id = uuid(&record.uid)?;
    if id != execution_id {
        return Err(ExecutionError::Foreign);
    }
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM work_plan_execution WHERE execution_id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let status = status.ok_or(ExecutionError::Unknown)?;
    let individual = record.subject_kind == SubjectKind::Individual;
    let encoded = encode(record, individual, WORK_PLAN_COLUMN, id, recording.subject)?;
    let replaced_by = record.replaced_by.as_ref().map(uuid).transpose()?;
    let updated = sqlx::query(
        "UPDATE work_plan_execution SET status = $2, replaced_by = $3, record = $4::jsonb, \
         record_sealed = $5, row_version = row_version + 1 \
         WHERE execution_id = $1 AND row_version = $6",
    )
    .bind(id)
    .bind(record.status.as_str())
    .bind(replaced_by)
    .bind(encoded.clear)
    .bind(encoded.sealed)
    .bind(row_version)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(ExecutionError::Conflict);
    }
    if status != record.status.as_str() {
        expected
            .moved
            .push((id, status, record.status.as_str().to_owned()));
    }
    Ok(())
}

async fn write_plan(
    tx: &mut PgConnection,
    execution_id: Uuid,
    plan: Write<'_, TaskPlanExecution>,
    expected: &mut Expected,
    scoping: &mut Scoping,
) -> Result<(), ExecutionError> {
    let (record, row_version) = match plan {
        Write::New(record) => (record, None),
        Write::Changed {
            record,
            row_version,
        } => (record, Some(row_version)),
    };
    if uuid(&record.work_plan_execution)? != execution_id {
        return Err(ExecutionError::Foreign);
    }
    let id = uuid(&record.uid)?;
    let json = serde_json::to_string(record)?;
    let Some(row_version) = row_version else {
        sqlx::query(
            "INSERT INTO task_plan_execution (plan_execution_id, execution_id, plan_id, \
             execution_number, started_by, status, record) \
             VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb)",
        )
        .bind(id)
        .bind(execution_id)
        .bind(&record.plan_id)
        .bind(record.execution_number)
        .bind(record.started_by.as_ref().map(uuid).transpose()?)
        .bind(record.status.as_str())
        .bind(json)
        .execute(&mut *tx)
        .await?;
        expected.created.push(id);
        scoping.opens.push(Opening {
            record: id,
            kind: ScopeKind::TaskPlan,
            enclosing: execution_id,
        });
        if ended(record.status.as_str()) {
            scoping.ends.push(id);
        }
        return Ok(());
    };
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM task_plan_execution \
         WHERE plan_execution_id = $1 AND execution_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(execution_id)
    .fetch_optional(&mut *tx)
    .await?;
    let status = status.ok_or(ExecutionError::Unknown)?;
    let updated = sqlx::query(
        "UPDATE task_plan_execution SET status = $2, record = $3::jsonb, \
         row_version = row_version + 1 WHERE plan_execution_id = $1 AND row_version = $4",
    )
    .bind(id)
    .bind(record.status.as_str())
    .bind(json)
    .bind(row_version)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(ExecutionError::Conflict);
    }
    if status != record.status.as_str() {
        expected
            .moved
            .push((id, status, record.status.as_str().to_owned()));
    }
    Ok(())
}

/// Inserts the item execution `id` of `execution_id` in the plan execution
/// `plan_execution`, returning the rows inserted: none when the plan
/// execution is not one of `execution_id`.
async fn insert_item(
    tx: &mut PgConnection,
    id: Uuid,
    execution_id: Uuid,
    plan_execution: Uuid,
    head: &ItemHead<'_>,
    encoded: &Encoded,
    listed: &crate::worklist::TaskColumns,
) -> Result<u64, ExecutionError> {
    let inserted = crate::worklist::bind_task_columns(
        sqlx::query(
            "INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, \
             is_group, item_id, execution_number, parent, retry_of, state, key_id, record, \
             record_sealed, seal_algorithm, owner_index, owner_ref_index, focus_index, \
             index_algorithm, priority_code, priority_rank, due_second, due_nanosecond, \
             due_unread, available_second, available_nanosecond, available_unread) \
             SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::jsonb, $12, $13, $14, $15, \
             $16, $17, $18, $19, $20, $21, $22, $23, $24, $25 \
             WHERE EXISTS (SELECT FROM task_plan_execution \
               WHERE plan_execution_id = $3 AND execution_id = $2)",
        )
        .bind(id)
        .bind(execution_id)
        .bind(plan_execution)
        .bind(head.is_group)
        .bind(head.item_id)
        .bind(head.execution_number)
        .bind(head.parent.map(uuid).transpose()?)
        .bind(head.retry_of.map(uuid).transpose()?)
        .bind(head.state.as_str())
        .bind(encoded.key_id)
        .bind(encoded.clear.as_deref())
        .bind(encoded.sealed.as_deref())
        .bind(encoded.seal_algorithm),
        listed,
    )
    .execute(&mut *tx)
    .await?;
    Ok(inserted.rows_affected())
}

async fn write_item(
    tx: &mut PgConnection,
    execution_id: Uuid,
    item: Write<'_, ItemExecution>,
    recording: Recording<'_>,
    expected: &mut Expected,
    scoping: &mut Scoping,
) -> Result<(), ExecutionError> {
    let (record, row_version) = match item {
        Write::New(record) => (record, None),
        Write::Changed {
            record,
            row_version,
        } => (record, Some(row_version)),
    };
    let head = item_head(record);
    let id = uuid(head.uid)?;
    let plan_execution = uuid(head.plan_execution)?;
    let encoded = encode(
        record,
        names_a_patient(record),
        ITEM_COLUMN,
        id,
        recording.subject,
    )?;
    let listed = crate::worklist::task_columns(record, encoded.key_id.and(recording.subject))?;
    let Some(row_version) = row_version else {
        let inserted = insert_item(
            tx,
            id,
            execution_id,
            plan_execution,
            &head,
            &encoded,
            &listed,
        )
        .await?;
        if inserted != 1 {
            return Err(ExecutionError::Foreign);
        }
        expected.created.push(id);
        scoping.opens.push(Opening {
            record: id,
            kind: if head.is_group {
                ScopeKind::Group
            } else {
                ScopeKind::TaskExecution
            },
            enclosing: head.parent.map(uuid).transpose()?.unwrap_or(plan_execution),
        });
        if ended(head.state.as_str()) {
            scoping.ends.push(id);
        }
        return Ok(());
    };
    let state: Option<String> = sqlx::query_scalar(
        "SELECT state FROM item_execution \
         WHERE item_execution_id = $1 AND execution_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(execution_id)
    .fetch_optional(&mut *tx)
    .await?;
    let state = state.ok_or(ExecutionError::Unknown)?;
    let updated = crate::worklist::bind_task_columns(
        sqlx::query(
            "UPDATE item_execution SET state = $2, key_id = $3, record = $4::jsonb, \
             record_sealed = $5, seal_algorithm = $6, row_version = row_version + 1, \
             owner_index = $8, owner_ref_index = $9, focus_index = $10, index_algorithm = $11, \
             priority_code = $12, priority_rank = $13, due_second = $14, due_nanosecond = $15, \
             due_unread = $16, available_second = $17, available_nanosecond = $18, \
             available_unread = $19 \
             WHERE item_execution_id = $1 AND row_version = $7",
        )
        .bind(id)
        .bind(head.state.as_str())
        .bind(encoded.key_id)
        .bind(encoded.clear)
        .bind(encoded.sealed)
        .bind(encoded.seal_algorithm)
        .bind(row_version),
        &listed,
    )
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(ExecutionError::Conflict);
    }
    if state != head.state.as_str() {
        expected
            .moved
            .push((id, state, head.state.as_str().to_owned()));
    }
    Ok(())
}

/// The sealed column of a context value's record.
const VALUE_COLUMN: &str = "context_value.record_sealed";

/// The UUID a present context value names when the value is a
/// `HIER_OBJECT_ID` whose value is a UUID, such as the `uid` of an
/// `EVALUATION_RESULT` a `result_variable` receives.
///
/// The store keeps it in the clear beside the value, so the retention purge
/// keeps a result while a running execution holds its `uid` (CDS 3.0.0
/// draft, "The evaluation service").
fn named_uid(value: &ContextValue) -> Option<Uuid> {
    let json = value.value.as_deref()?;
    if json.get("_type")?.as_str()? != "HIER_OBJECT_ID" {
        return None;
    }
    // NOTE: CDS 3.0.0 draft, "The evaluation service": a result uid is a UUID, so any other value names no result.
    let id = <HierObjectId as serde::Deserialize>::deserialize(json).ok()?;
    Uuid::try_parse(id.value()).ok()
}

async fn write_value(
    tx: &mut PgConnection,
    execution_id: Uuid,
    value: &ContextValue,
    recording: Recording<'_>,
    expected: &mut Expected,
) -> Result<(), ExecutionError> {
    if uuid(&value.work_plan_execution)? != execution_id {
        return Err(ExecutionError::Foreign);
    }
    let subject_kind: Option<String> =
        sqlx::query_scalar("SELECT subject_kind FROM work_plan_execution WHERE execution_id = $1")
            .bind(execution_id)
            .fetch_optional(&mut *tx)
            .await?;
    let individual = subject_kind.ok_or(ExecutionError::Unknown)? == "individual";
    let scope = value.scope.as_ref().map(uuid).transpose()?;
    let id = scope.unwrap_or(execution_id);
    let encoded = encode(
        value,
        individual,
        &format!("{VALUE_COLUMN}/{}", value.variable),
        id,
        recording.subject,
    )?;
    sqlx::query(
        "INSERT INTO context_value (execution_id, variable, scope, value_state, key_id, record, \
         record_sealed, seal_algorithm, names_uid) VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7, $8, $9) \
         ON CONFLICT (execution_id, variable, scope) DO UPDATE SET value_state = EXCLUDED.value_state, \
         key_id = EXCLUDED.key_id, record = EXCLUDED.record, record_sealed = EXCLUDED.record_sealed, \
         seal_algorithm = EXCLUDED.seal_algorithm, names_uid = EXCLUDED.names_uid, \
         row_version = context_value.row_version + 1",
    )
    .bind(execution_id)
    .bind(&value.variable)
    .bind(scope)
    .bind(value.state.as_str())
    .bind(encoded.key_id)
    .bind(encoded.clear)
    .bind(encoded.sealed)
    .bind(encoded.seal_algorithm)
    .bind(named_uid(value))
    .execute(&mut *tx)
    .await?;
    expected.values.push(value.variable.clone());
    Ok(())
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

/// What the events of a write must record: each record it created, and
/// each status or state it moved, from and to.
#[derive(Default)]
struct Expected {
    created: Vec<Uuid>,
    moved: Vec<(Uuid, String, String)>,
    values: Vec<String>,
}

/// What one event records of the execution records.
enum Records {
    /// The creation of a record, in its first status or state.
    Created(Uuid),
    /// A move of a record from one status or state to another.
    Moved(Uuid, String, String),
    /// A change of a context variable's value.
    Value(String),
    /// None of these.
    Other,
}

fn records(event: &ExecutionEvent) -> Result<Records, ExecutionError> {
    Ok(match event {
        ExecutionEvent::ExecutionStatusEvent(status) => match status.as_ref() {
            ExecutionStatusEvent::ExecutionStatusEvent(data) => match &data.from_status {
                Some(from) => Records::Moved(
                    uuid(&data.target)?,
                    from.as_str().to_owned(),
                    data.to_status.as_str().to_owned(),
                ),
                None => Records::Created(uuid(&data.target)?),
            },
            ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(created) => {
                Records::Created(uuid(&created.target)?)
            }
            ExecutionStatusEvent::TaskPlanExecutionCreatedEvent(created) => {
                Records::Created(uuid(&created.target)?)
            }
        },
        ExecutionEvent::TaskTransitionEvent(transition) => match transition.as_ref() {
            TaskTransitionEvent::TaskTransitionEvent(data) => match &data.from_state {
                Some(from) => Records::Moved(
                    uuid(&data.item_execution)?,
                    from.as_str().to_owned(),
                    data.to_state.as_str().to_owned(),
                ),
                None => Records::Created(uuid(&data.item_execution)?),
            },
            TaskTransitionEvent::ItemExecutionCreatedEvent(created) => {
                Records::Created(uuid(&created.item_execution)?)
            }
        },
        ExecutionEvent::ContextEvent(event) => Records::Value(event.variable.clone()),
        _ => Records::Other,
    })
}

/// Appends `events` to the history of `execution_id` and checks that they
/// record exactly what `expected` holds.
async fn append(
    tx: &mut PgConnection,
    execution_id: Uuid,
    recording: Recording<'_>,
    events: Vec<Pending>,
    expected: &mut Expected,
) -> Result<Head, ExecutionError> {
    let target = EventTarget {
        instance_id: execution_id,
        data_category: recording.data_category,
        subject: recording.subject,
    };
    let mut head = None;
    let mut fresh = Vec::new();
    for pending in events {
        let (appended, event) = history::append_event(tx, target, |seq| pending.at(seq)).await?;
        match records(&event)? {
            Records::Created(id) => {
                let found = expected
                    .created
                    .iter()
                    .position(|created| *created == id)
                    .ok_or(ExecutionError::Mismatch)?;
                expected.created.swap_remove(found);
                fresh.push(id);
            }
            // NOTE: PROC 2.0.0 draft, "Group subjects": a record created and moved in one write,
            // such as a task whose focus does not resolve, is stored in the state its last event gives.
            Records::Moved(id, ..) if fresh.contains(&id) => {}
            Records::Moved(id, from, to) => {
                let found = expected
                    .moved
                    .iter()
                    .position(|moved| moved.0 == id && moved.1 == from && moved.2 == to)
                    .ok_or(ExecutionError::Mismatch)?;
                expected.moved.swap_remove(found);
            }
            Records::Value(variable) => expected.values.retain(|value| *value != variable),
            Records::Other => {}
        }
        head = Some(appended);
    }
    let head = head.ok_or(ExecutionError::Unrecorded)?;
    if !expected.created.is_empty() || !expected.moved.is_empty() || !expected.values.is_empty() {
        return Err(ExecutionError::Mismatch);
    }
    Ok(head)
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
        "SELECT status, record::text, record_sealed, key_id, seal_algorithm, row_version \
             FROM work_plan_execution WHERE execution_id = $1",
    )
    .bind(execution_id)
    .fetch_optional(&mut *conn)
    .await?;
    let row = row.ok_or(ExecutionError::Unknown)?;
    let head: Option<Uuid> = sqlx::query_scalar(
        "SELECT segment_id FROM history_segment WHERE instance_id = $1 \
         ORDER BY first_seq DESC LIMIT 1",
    )
    .bind(execution_id)
    .fetch_optional(&mut *conn)
    .await?;
    work_plan_from_row(execution_id, row, head, key)
}

/// Opens the work plan execution row `row` of `execution_id` with `key`,
/// with its `history_head` the segment `head`.
pub(crate) fn work_plan_from_row(
    execution_id: Uuid,
    row: WorkPlanRow,
    head: Option<Uuid>,
    key: Option<&SubjectKey>,
) -> Result<Stored<WorkPlanExecution>, ExecutionError> {
    let (status, clear, sealed, key_id, seal_algorithm, row_version) = row;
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
         WHERE execution_id = $1 ORDER BY plan_id, execution_number",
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
    key: Option<&SubjectKey>,
) -> Result<Stored<ItemExecution>, ExecutionError> {
    let row: Option<ItemRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM item_execution WHERE item_execution_id = $1"
    )))
    .bind(item_execution_id)
    .fetch_optional(&mut *conn)
    .await?;
    item_from_row(row.ok_or(ExecutionError::Unknown)?, key)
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
    key: Option<&SubjectKey>,
) -> Result<Vec<Stored<ItemExecution>>, ExecutionError> {
    let rows: Vec<ItemRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM item_execution WHERE execution_id = $1 \
         ORDER BY plan_execution_id, item_id, execution_number"
    )))
    .bind(execution_id)
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter()
        .map(|row| item_from_row(row, key))
        .collect()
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
    let rows: Vec<ItemRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM item_execution WHERE execution_id = $1 \
         ORDER BY plan_execution_id, item_id, execution_number"
    )))
    .bind(execution_id)
    .fetch_all(&mut *conn)
    .await?;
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

/// A `replace_execution`: the old execution as [`ferrotask_engine::execution::replace`]
/// ends it, and the new one on a newer version of its definition.
#[derive(Debug, Clone, PartialEq)]
pub struct Replacement<'a> {
    /// The content hash of the new definition version.
    pub artefact: &'a [u8; 32],
    /// What the old execution's end changes; its work plan execution is
    /// `abandoned` with `replaced_by` naming the new one.
    pub old: Change<'a>,
    /// The holds the old execution's end opens on a person's started tasks.
    pub holds: &'a [Hold],
    /// The old execution's events.
    pub old_events: Vec<Pending>,
    /// The new execution, `planned` with `replaces` naming the old one.
    pub new: &'a WorkPlanExecution,
    /// The new execution's events, its creation first.
    pub new_events: Vec<Pending>,
}

/// Stores a replacement inside `tx`, each execution naming the other.
///
/// The old execution ends abandoned naming the new one, and the new one is
/// created for the same subject on a newer version of the old one's
/// definition naming the old one; each history names the other (rule E16).
/// It returns the old execution's history head.
///
/// # Errors
///
/// Returns [`ExecutionError::Unknown`] for an old execution the store does
/// not hold, [`ExecutionError::Ended`] for one that has ended,
/// [`ExecutionError::Replacement`] when the two records or their events do
/// not name each other, the new subject differs or the key is not the old
/// one's,
/// [`ExecutionError::NotANewVersion`] when the artefact is no other version
/// of the old one's, and the [`ExecutionError`] of [`write()`] or [`create`].
pub async fn replace(
    tx: &mut PgConnection,
    replacement: Replacement<'_>,
    recording: Recording<'_>,
) -> Result<Head, ExecutionError> {
    let Some((old, _)) = replacement.old.work_plan else {
        return Err(ExecutionError::Replacement);
    };
    let old_id = uuid(&old.uid)?;
    let new_id = uuid(&replacement.new.uid)?;
    let names_each_other = old.status == ExecutionStatus::Abandoned
        && old.replaced_by.as_ref().map(uuid).transpose()? == Some(new_id)
        && replacement.new.replaces.as_ref().map(uuid).transpose()? == Some(old_id)
        && old.subject == replacement.new.subject
        && old.ehr_id == replacement.new.ehr_id
        && events_name(&replacement.old_events, old_id, new_id)
        && events_name(&replacement.new_events, new_id, old_id);
    if !names_each_other {
        return Err(ExecutionError::Replacement);
    }
    let running: Option<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT status, key_id FROM work_plan_execution WHERE execution_id = $1 FOR UPDATE",
    )
    .bind(old_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (status, key_id) = running.ok_or(ExecutionError::Unknown)?;
    if crate::erasure::ENDED.contains(&status.as_str()) {
        return Err(ExecutionError::Ended(status));
    }
    if key_id != recording.subject.map(SubjectKey::key_id) {
        return Err(ExecutionError::Replacement);
    }
    let new_version: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM work_plan_execution e, artefact old, artefact new \
         WHERE e.execution_id = $1 AND old.content_hash = e.artefact_hash \
         AND new.content_hash = $2 AND new.content_hash <> old.content_hash \
         AND new.kind = 'tp' AND old.kind = 'tp' \
         AND regexp_replace(new.declared_id, '\\.v[0-9]+\\.[0-9]+\\.[0-9]+.*$', '') \
           = regexp_replace(old.declared_id, '\\.v[0-9]+\\.[0-9]+\\.[0-9]+.*$', ''))",
    )
    .bind(old_id)
    .bind(replacement.artefact.as_slice())
    .fetch_one(&mut *tx)
    .await?;
    // NOTE: PROC 2.0.0 draft, "Running executions and new definition versions": a newer version shares the identifier up to its version part.
    if !new_version {
        return Err(ExecutionError::NotANewVersion);
    }
    // NOTE: the new execution goes first, since the old one's replaced_by references it.
    create(
        tx,
        replacement.artefact,
        replacement.new,
        replacement.new_events,
        recording,
    )
    .await?;
    for hold in replacement.holds {
        crate::moves::insert_hold(tx, old_id, hold)
            .await
            .map_err(|error| ExecutionError::Hold(Box::new(error)))?;
    }
    let head = write(
        tx,
        old_id,
        &replacement.old,
        replacement.old_events,
        recording,
    )
    .await?;
    Ok(head)
}

/// Whether `events` hold a status event of `execution` naming `other`: its
/// end in `related_execution`, or its creation in `replaces`.
fn events_name(events: &[Pending], execution: Uuid, other: Uuid) -> bool {
    events.iter().any(|pending| {
        let ExecutionEvent::ExecutionStatusEvent(status) = pending.event() else {
            return false;
        };
        let (target, related) = match status.as_ref() {
            ExecutionStatusEvent::ExecutionStatusEvent(data) => {
                (&data.target, data.related_execution.as_ref())
            }
            ExecutionStatusEvent::WorkPlanExecutionCreatedEvent(created) => {
                (&created.target, created.replaces.as_ref())
            }
            ExecutionStatusEvent::TaskPlanExecutionCreatedEvent(_) => return false,
        };
        uuid(target).ok() == Some(execution) && related.and_then(|id| uuid(id).ok()) == Some(other)
    })
}
