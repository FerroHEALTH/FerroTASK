// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task priority an A2b `worklist_priority` output sets, its revert,
//! and a clinician's reset and pin (`docs/architecture.md` sections 8.1,
//! 10.1 and 10.2).
//!
//! An unattended act ([`apply`]) sets the output's `task priority` code on
//! every open task execution of the evaluated subject that no reset or
//! contest pins, through the PROC 2.0.0 draft's `set_priority` with
//! `source` `service`: the task record, its `priority_set` event and a
//! `worklist_priority` row naming the code, the priority the task held
//! before, the grant and OPT hashes the act ran under and the decision
//! record, in one transaction. [`revert`] ends one such act once its
//! authorisation has ended: the task gets its prior priority back through
//! `set_priority` with `source` `service` and a `priority_set` event naming
//! the cause, unless a performer has replaced the act's value since, and a
//! `revert` row records the cause either way. A clinician's [`reset`] and
//! [`clear_pin`] are control-plane changes, each written with its journal
//! entry. The rows hold ids and codes only. No specification governs the
//! store: our own design.

use ferrotask_engine::automation::run::{Revert, RevertCause, reverted};
use ferrotask_engine::history::{Attribution, Header, Pending};
use ferrotask_engine::worklist::Priority;
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::structure_event::StructureEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde_json::value::RawValue;
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::execution::{self, Change, ExecutionError, Write};
use crate::journal::{Appended, EntryType, JournalError, JournalSigner, SinkView, append};
use crate::seal::{Kek, SubjectKey};
use crate::subject::{self, SubjectError};
use crate::transition::Recording;

/// The task states an unattended act and a revert set a priority on.
const OPEN: [&str; 3] = ["available", "underway", "suspended"];

/// A priority write or read that failed; the caller's transaction then
/// commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PriorityError {
    /// A task record could not be read or written with its event.
    #[error(transparent)]
    Execution(#[from] ExecutionError),
    /// The event refused the change.
    #[error(transparent)]
    Event(#[from] ferrotask_engine::history::EventRefusal),
    /// The subject key of a task could not be opened.
    #[error(transparent)]
    Subject(#[from] SubjectError),
    /// The journal refused a control-plane change.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// A journal entry could not be framed.
    #[error("a worklist priority journal entry could not be framed")]
    Entry(#[source] serde_json::Error),
    /// A stored code is outside the `task priority` group.
    #[error("a stored worklist priority is no task priority code")]
    Code,
    /// The item execution is no open task execution of this store.
    #[error("the task execution is not open")]
    NotOpen,
    /// The task carries no priority an unattended act set, so a reset has
    /// nothing to reset.
    #[error("no unattended act set the task's priority")]
    NotAutomated,
    /// The task is not pinned, so there is no pin to clear.
    #[error("the task is not pinned")]
    NotPinned,
    /// A statement failed.
    #[error("a worklist priority statement failed")]
    Store(#[from] sqlx::Error),
}

/// One unattended act: a `worklist_priority` value for one subject.
#[derive(Clone, Copy)]
pub struct Applying<'a> {
    /// The subject's key, which names its task executions.
    pub subject: &'a SubjectKey,
    /// The `task priority` code the output gave.
    pub code: Priority,
    /// The content hash of the module.
    pub artefact_hash: &'a [u8; 32],
    /// The grant the act ran under.
    pub grant_id: i64,
    /// The OPT hashes of the program it ran under.
    pub template_hashes: &'a [[u8; 32]],
    /// The decision record of the evaluation.
    pub decision_record: &'a str,
    /// The instant of the act.
    pub now: &'a ZonedDateTime,
    /// FerroTASK's service identity, the act's actor.
    pub service: &'a PartyProxy,
    /// The data category the events follow.
    pub data_category: &'a str,
}

impl std::fmt::Debug for Applying<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Applying")
            .field("code", &self.code)
            .field("grant_id", &self.grant_id)
            .finish_non_exhaustive()
    }
}

/// An open task of a subject, as a write reads it.
struct Open {
    execution_id: Uuid,
    task: TaskExecution,
    row_version: i64,
}

/// Reads the task execution `item`, opening its record with `key`.
async fn task(
    tx: &mut PgConnection,
    item: Uuid,
    key: Option<&SubjectKey>,
) -> Result<Open, PriorityError> {
    let stored = execution::item(tx, item, key).await?;
    match stored.record {
        ItemExecution::TaskExecution(task) => Ok(Open {
            execution_id: stored.execution_id,
            task: *task,
            row_version: stored.row_version,
        }),
        ItemExecution::GroupExecution(_) => Err(PriorityError::NotOpen),
    }
}

/// Whether `task` is one of the open states.
fn open(task: &TaskExecution) -> bool {
    OPEN.contains(&task.state.as_str())
}

/// Writes `priority` on `open` with its `priority_set` event, attributed
/// to `source` and `actor`, at `now`.
async fn set(
    tx: &mut PgConnection,
    open: Open,
    priority: Option<Priority>,
    attribution: (EventSource, &PartyProxy),
    comment: Option<&'static str>,
    now: &ZonedDateTime,
    recording: Recording<'_>,
) -> Result<(), PriorityError> {
    let header = Header::new(
        now,
        Attribution::new(attribution.0.clone(), Some(attribution.1.clone()))?,
    );
    let event = StructureEvent {
        sequence: 0,
        time: header.time().clone(),
        source: attribution.0,
        actor: Some(Box::new(attribution.1.clone())),
        reason: None,
        comment: comment.map(str::to_owned),
        kind: StructureEventKind::PrioritySet,
        item_execution: Some(open.task.uid.clone()),
        item_id: Some(open.task.item_id.clone()),
        record: None,
        code: priority.map(|priority| Box::new(priority.coded())),
        instant: None,
    };
    let mut task = open.task;
    task.priority = priority.map(|priority| Box::new(priority.coded()));
    let record = ItemExecution::from(task);
    execution::write(
        tx,
        open.execution_id,
        &Change {
            items: vec![Write::Changed {
                record: &record,
                row_version: open.row_version,
            }],
            ..Change::default()
        },
        vec![Pending::new(ExecutionEvent::from(event))?],
        recording,
    )
    .await?;
    Ok(())
}

/// Returns whether a reset or a contest pins the task execution `item`: a
/// pinning row after its newest pin clear.
///
/// # Errors
///
/// Returns [`PriorityError::Store`] when the read fails.
pub async fn pinned(conn: &mut PgConnection, item: Uuid) -> Result<bool, PriorityError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM worklist_priority p WHERE p.task_execution_id = $1 AND p.pins \
           AND p.priority_id > coalesce((SELECT max(c.priority_id) FROM worklist_priority c \
             WHERE c.task_execution_id = $1 AND c.kind = 'pin_clear'), 0))",
    )
    .bind(item)
    .fetch_one(conn)
    .await?)
}

/// Applies one unattended act inside `tx` and returns the tasks it set.
///
/// It sets its code on every open task execution of its subject that is
/// not pinned and holds another priority, each with its `priority_set`
/// event and `value` row, in uid order.
///
/// # Errors
///
/// Returns [`PriorityError`] when a read or write fails; the caller's
/// transaction then commits nothing.
pub async fn apply(
    tx: &mut PgConnection,
    applying: &Applying<'_>,
) -> Result<Vec<Uuid>, PriorityError> {
    let key_id = applying.subject.key_id();
    let items: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.item_execution_id FROM item_execution i \
         JOIN work_plan_execution w ON w.execution_id = i.execution_id \
         WHERE NOT i.is_group AND i.state = ANY($2) \
           AND (i.key_id = $1 OR (i.key_id IS NULL AND w.key_id = $1)) \
         ORDER BY i.item_execution_id FOR UPDATE OF i",
    )
    .bind(key_id)
    .bind(OPEN.as_slice())
    .fetch_all(&mut *tx)
    .await?;
    let recording = Recording {
        data_category: applying.data_category,
        subject: Some(applying.subject),
        service: None,
        keyring: None,
    };
    let templates: Vec<&[u8]> = applying
        .template_hashes
        .iter()
        .map(<[u8; 32]>::as_slice)
        .collect();
    let mut set_on = Vec::new();
    for item in items {
        if pinned(tx, item).await? {
            continue;
        }
        let open = task(tx, item, Some(applying.subject)).await?;
        let prior = open.task.priority.as_deref().and_then(Priority::of);
        if prior == Some(applying.code) {
            continue;
        }
        let execution_id = open.execution_id;
        set(
            tx,
            open,
            Some(applying.code),
            (EventSource::Service, applying.service),
            None,
            applying.now,
            recording,
        )
        .await?;
        sqlx::query(
            "INSERT INTO worklist_priority (execution_id, task_execution_id, priority, prior_priority, \
             artefact_hash, grant_id, template_hashes, decision_record) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(execution_id)
        .bind(item)
        .bind(applying.code.code())
        .bind(prior.map(Priority::code))
        .bind(applying.artefact_hash.as_slice())
        .bind(applying.grant_id)
        .bind(&templates)
        .bind(applying.decision_record)
        .execute(&mut *tx)
        .await?;
        set_on.push(item);
    }
    Ok(set_on)
}

/// An unattended act whose value is the current row of its task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveValue {
    /// The row.
    pub priority_id: i64,
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The task execution.
    pub task: Uuid,
    /// The code the act set.
    pub code: Priority,
    /// The priority the task held before it.
    pub prior: Option<Priority>,
    /// The module's content hash.
    pub artefact_hash: [u8; 32],
    /// The grant it ran under.
    pub grant_id: i64,
    /// The OPT hashes of the program it ran under.
    pub template_hashes: Vec<[u8; 32]>,
    /// Its decision record.
    pub decision_record: String,
}

/// The columns of a live value row.
type ValueRow = (
    i64,
    Uuid,
    Uuid,
    String,
    Option<String>,
    Vec<u8>,
    i64,
    Vec<Vec<u8>>,
    String,
);

fn code(text: &str) -> Result<Priority, PriorityError> {
    Priority::from_code(text).ok_or(PriorityError::Code)
}

fn hash(bytes: Vec<u8>) -> Result<[u8; 32], PriorityError> {
    bytes.try_into().map_err(|_not_32| PriorityError::Code)
}

/// Returns every unattended act whose value row is the newest row of its
/// task, in row order.
///
/// # Errors
///
/// Returns [`PriorityError::Store`] when the read fails and
/// [`PriorityError::Code`] for a stored code or hash out of its form.
pub async fn live_values(conn: &mut PgConnection) -> Result<Vec<LiveValue>, PriorityError> {
    let rows: Vec<ValueRow> = sqlx::query_as(
        "SELECT p.priority_id, p.execution_id, p.task_execution_id, p.priority, p.prior_priority, \
           p.artefact_hash, p.grant_id, p.template_hashes, p.decision_record \
         FROM worklist_priority p \
         WHERE p.kind = 'value' AND p.priority_id = (SELECT max(n.priority_id) \
           FROM worklist_priority n WHERE n.task_execution_id = p.task_execution_id) \
         ORDER BY p.priority_id",
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter().map(live_value).collect()
}

/// Reads one value row.
fn live_value(
    (priority_id, execution_id, task, set, prior, artefact, grant_id, templates, record): ValueRow,
) -> Result<LiveValue, PriorityError> {
    Ok(LiveValue {
        priority_id,
        execution_id,
        task,
        code: code(&set)?,
        prior: prior.as_deref().map(code).transpose()?,
        artefact_hash: hash(artefact)?,
        grant_id,
        template_hashes: templates.into_iter().map(hash).collect::<Result<_, _>>()?,
        decision_record: record,
    })
}

/// Returns the acts of contested decisions still to revert, in row order.
///
/// Each is an unattended act of a contested decision (section 10.2) that
/// no revert has followed yet and no later act has replaced, of the
/// decision record `decision` alone when one is named.
///
/// # Errors
///
/// Returns [`PriorityError::Store`] when the read fails and
/// [`PriorityError::Code`] for a stored code or hash out of its form.
pub async fn contested_values(
    conn: &mut PgConnection,
    decision: Option<Uuid>,
) -> Result<Vec<LiveValue>, PriorityError> {
    let rows: Vec<ValueRow> = sqlx::query_as(
        "SELECT p.priority_id, p.execution_id, p.task_execution_id, p.priority, p.prior_priority, \
           p.artefact_hash, p.grant_id, p.template_hashes, p.decision_record \
         FROM worklist_priority p \
         WHERE p.kind = 'value' \
           AND ($1::uuid IS NULL OR p.decision_record = $1::text) \
           AND EXISTS (SELECT 1 FROM contest c WHERE c.output = 'worklist_priority' \
             AND c.decision_record::text = p.decision_record) \
           AND NOT EXISTS (SELECT 1 FROM worklist_priority n \
             WHERE n.task_execution_id = p.task_execution_id AND n.priority_id > p.priority_id \
               AND n.kind IN ('value', 'revert')) \
         ORDER BY p.priority_id",
    )
    .bind(decision)
    .fetch_all(conn)
    .await?;
    rows.into_iter().map(live_value).collect()
}

/// Appends, for every task an act of the decision record `decision` set a
/// value on, a row of `kind` naming `journal_entry` inside `tx`, pinning
/// the task when `pins`; returns the tasks in uid order.
async fn per_task(
    tx: &mut PgConnection,
    decision: Uuid,
    kind: &str,
    pins: bool,
    journal_entry: &[u8; 32],
) -> Result<Vec<Uuid>, PriorityError> {
    Ok(sqlx::query_scalar(
        "INSERT INTO worklist_priority (execution_id, task_execution_id, artefact_hash, \
           decision_record, pins, kind, journal_entry) \
         SELECT execution_id, task_execution_id, artefact_hash, decision_record, $3, $2, $4 \
         FROM (SELECT DISTINCT ON (task_execution_id) execution_id, task_execution_id, \
             artefact_hash, decision_record \
           FROM worklist_priority WHERE decision_record = $1::text AND kind = 'value' \
           ORDER BY task_execution_id, priority_id) AS acted \
         ORDER BY task_execution_id \
         RETURNING task_execution_id",
    )
    .bind(decision)
    .bind(kind)
    .bind(pins)
    .bind(journal_entry.as_slice())
    .fetch_all(&mut *tx)
    .await?)
}

/// Pins every task a contested decision set a value on.
///
/// Inside `tx`, each task an act of the decision record `decision` set a
/// value on gets a `contest` row naming the contest's `journal_entry`; the
/// tasks are returned, none when the decision set no priority.
///
/// # Errors
///
/// Returns [`PriorityError::Store`] when a statement fails.
pub async fn pin_contested(
    tx: &mut PgConnection,
    decision: Uuid,
    journal_entry: &[u8; 32],
) -> Result<Vec<Uuid>, PriorityError> {
    per_task(tx, decision, "contest", true, journal_entry).await
}

/// Records, inside `tx`, the reviewer's outcome on the contested decision
/// record `decision` with a `review` row per task it pinned, naming the
/// outcome's `journal_entry`; the pin stays.
///
/// # Errors
///
/// Returns [`PriorityError::Store`] when a statement fails.
pub async fn note_review(
    tx: &mut PgConnection,
    decision: Uuid,
    journal_entry: &[u8; 32],
) -> Result<Vec<Uuid>, PriorityError> {
    per_task(tx, decision, "review", false, journal_entry).await
}

/// The key a task execution's record is sealed under: its own row's, else
/// its execution's.
async fn key_of(
    tx: &mut PgConnection,
    item: Uuid,
    kek: &Kek,
) -> Result<Option<SubjectKey>, PriorityError> {
    let key_id: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT coalesce(i.key_id, w.key_id) FROM item_execution i \
         JOIN work_plan_execution w ON w.execution_id = i.execution_id \
         WHERE i.item_execution_id = $1",
    )
    .bind(item)
    .fetch_optional(&mut *tx)
    .await?;
    match key_id.flatten() {
        Some(key_id) => Ok(subject::key_by_id(&mut *tx, key_id, kek).await?),
        None => Ok(None),
    }
}

/// What a revert of one act did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reverted {
    /// The task got its prior priority back.
    SetBack,
    /// A performer's priority since the act, or the task's end, left it as
    /// it was.
    LeftAsIs,
}

/// One revert: the act, why its authorisation ended, and who writes it.
#[derive(Clone, Copy)]
pub struct Reverting<'a> {
    /// The act.
    pub value: &'a LiveValue,
    /// The change that ended its authorisation.
    pub cause: RevertCause,
    /// The instant of the revert.
    pub now: &'a ZonedDateTime,
    /// FerroTASK's service identity, the revert's actor.
    pub service: &'a PartyProxy,
    /// The data category the events follow.
    pub data_category: &'a str,
}

impl std::fmt::Debug for Reverting<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reverting")
            .field("priority_id", &self.value.priority_id)
            .field("cause", &self.cause)
            .finish_non_exhaustive()
    }
}

/// Reverts one act inside `tx`.
///
/// The task's record opens under a subject key wrapped under `kek`. An
/// open task still carrying the act's value gets its prior priority back
/// with a `priority_set` event naming the cause, and a `revert` row
/// records the cause whatever the task holds.
///
/// # Errors
///
/// Returns [`PriorityError`] when a read or write fails; the caller's
/// transaction then commits nothing.
pub async fn revert(
    tx: &mut PgConnection,
    kek: &Kek,
    reverting: &Reverting<'_>,
) -> Result<Reverted, PriorityError> {
    let value = reverting.value;
    let key = key_of(tx, value.task, kek).await?;
    let open_task = task(tx, value.task, key.as_ref()).await?;
    let mut done = Reverted::LeftAsIs;
    if open(&open_task.task) {
        let current = open_task.task.priority.as_deref();
        if let Revert::SetBack(prior) = reverted(current, value.code, value.prior) {
            set(
                tx,
                open_task,
                prior,
                (EventSource::Service, reverting.service),
                Some(reverting.cause.comment()),
                reverting.now,
                Recording {
                    data_category: reverting.data_category,
                    subject: key.as_ref(),
                    service: None,
                    keyring: None,
                },
            )
            .await?;
            done = Reverted::SetBack;
        }
    }
    sqlx::query(
        "INSERT INTO worklist_priority (execution_id, task_execution_id, artefact_hash, \
         decision_record, kind, cause) VALUES ($1, $2, $3, $4, 'revert', $5)",
    )
    .bind(value.execution_id)
    .bind(value.task)
    .bind(value.artefact_hash.as_slice())
    .bind(&value.decision_record)
    .bind(reverting.cause.code())
    .execute(&mut *tx)
    .await?;
    Ok(done)
}

/// The newest row of the task execution `item` that names an artefact and
/// a decision record, which a reset or a pin clear names in turn.
async fn named(
    tx: &mut PgConnection,
    item: Uuid,
) -> Result<Option<(Uuid, Vec<u8>, String)>, PriorityError> {
    Ok(sqlx::query_as(
        "SELECT execution_id, artefact_hash, decision_record FROM worklist_priority \
         WHERE task_execution_id = $1 ORDER BY priority_id DESC LIMIT 1",
    )
    .bind(item)
    .fetch_optional(&mut *tx)
    .await?)
}

/// A control-plane `worklist_priority` journal entry.
#[derive(serde::Serialize, serde::Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    execution: Uuid,
    task: Uuid,
    artefact_hash: String,
    decision_record: String,
    priority: Option<String>,
    by: String,
}

/// Frames and appends `entry` to the journal.
async fn journal(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    entry: &Entry,
) -> Result<Appended, PriorityError> {
    let framed = serde_json::to_string(entry)
        .and_then(RawValue::from_string)
        .map_err(PriorityError::Entry)?;
    Ok(append(tx, signer, &framed, view).await?)
}

/// Returns whether an unattended act has set the priority of the task
/// execution `item`, so a performer's `set_priority` on it is a reset
/// ([`reset`], section 10.2).
///
/// # Errors
///
/// Returns [`PriorityError::Store`] when the read fails.
pub async fn automated(conn: &mut PgConnection, item: Uuid) -> Result<bool, PriorityError> {
    Ok(named(conn, item).await?.is_some())
}

/// A clinician's reset: who resets which task to what.
#[derive(Clone, Copy)]
pub struct Reset<'a> {
    /// The task execution.
    pub task: Uuid,
    /// The priority the clinician sets; none clears it.
    pub priority: Option<Priority>,
    /// The clinician, the event's actor.
    pub performer: &'a PartyProxy,
    /// The clinician's token subject, which the journal entry names.
    pub by: &'a str,
    /// The instant of the reset.
    pub now: &'a ZonedDateTime,
    /// The data category the event follows.
    pub data_category: &'a str,
}

impl std::fmt::Debug for Reset<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reset")
            .field("task", &self.task)
            .field("priority", &self.priority)
            .finish_non_exhaustive()
    }
}

/// A clinician's reset of an A2b priority inside `tx` (section 10.2).
///
/// The task takes the clinician's priority through `set_priority` with
/// `source` `performer`, and a `reset` row with no value pins it, written
/// with its journal entry.
///
/// # Errors
///
/// Returns [`PriorityError::NotAutomated`] for a task no unattended act
/// set a priority on, [`PriorityError::NotOpen`] for a task that is not
/// open, [`PriorityError::Journal`] when the journal refuses the change,
/// and another [`PriorityError`] when a read or write fails.
pub async fn reset(
    tx: &mut Transaction<'_, Postgres>,
    kek: &Kek,
    signer: &dyn JournalSigner,
    view: SinkView,
    reset: &Reset<'_>,
) -> Result<Appended, PriorityError> {
    let (execution_id, artefact_hash, decision_record) = named(tx, reset.task)
        .await?
        .ok_or(PriorityError::NotAutomated)?;
    let key = key_of(tx, reset.task, kek).await?;
    let open_task = task(tx, reset.task, key.as_ref()).await?;
    if !open(&open_task.task) {
        return Err(PriorityError::NotOpen);
    }
    set(
        tx,
        open_task,
        reset.priority,
        (EventSource::Performer, reset.performer),
        None,
        reset.now,
        Recording {
            data_category: reset.data_category,
            subject: key.as_ref(),
            service: None,
            keyring: None,
        },
    )
    .await?;
    let appended = journal(
        tx,
        signer,
        view,
        &Entry {
            kind: EntryType::PriorityReset.name().to_owned(),
            execution: execution_id,
            task: reset.task,
            artefact_hash: hex::encode(&artefact_hash),
            decision_record: decision_record.clone(),
            priority: reset.priority.map(|priority| priority.code().to_owned()),
            by: reset.by.to_owned(),
        },
    )
    .await?;
    sqlx::query(
        "INSERT INTO worklist_priority (execution_id, task_execution_id, artefact_hash, \
         decision_record, pins, kind, journal_entry) VALUES ($1, $2, $3, $4, true, 'reset', $5)",
    )
    .bind(execution_id)
    .bind(reset.task)
    .bind(&artefact_hash)
    .bind(&decision_record)
    .bind(appended.entry_hash.as_slice())
    .execute(&mut **tx)
    .await?;
    Ok(appended)
}

/// A clinician's clear of the pin on the task execution `item` inside
/// `tx`, by the token subject `by`, written with its journal entry; an
/// unattended act may set its priority again from then on.
///
/// # Errors
///
/// Returns [`PriorityError::NotPinned`] for a task no reset or contest
/// pins, [`PriorityError::Journal`] when the journal refuses the change,
/// and another [`PriorityError`] when a read or write fails.
pub async fn clear_pin(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    item: Uuid,
    by: &str,
) -> Result<Appended, PriorityError> {
    if !pinned(tx, item).await? {
        return Err(PriorityError::NotPinned);
    }
    let (execution_id, artefact_hash, decision_record) =
        named(tx, item).await?.ok_or(PriorityError::NotPinned)?;
    let appended = journal(
        tx,
        signer,
        view,
        &Entry {
            kind: EntryType::PinClear.name().to_owned(),
            execution: execution_id,
            task: item,
            artefact_hash: hex::encode(&artefact_hash),
            decision_record: decision_record.clone(),
            priority: None,
            by: by.to_owned(),
        },
    )
    .await?;
    sqlx::query(
        "INSERT INTO worklist_priority (execution_id, task_execution_id, artefact_hash, \
         decision_record, kind, journal_entry) VALUES ($1, $2, $3, $4, 'pin_clear', $5)",
    )
    .bind(execution_id)
    .bind(item)
    .bind(&artefact_hash)
    .bind(&decision_record)
    .bind(appended.entry_hash.as_slice())
    .execute(&mut **tx)
    .await?;
    Ok(appended)
}

/// Applies a reset or pin clear entry again, for the journal replay.
///
/// The verified entry of `kind` adds, inside `tx` under its journal entry
/// `entry_hash` (section 8.5), its pinning `reset` row or its `pin_clear`
/// row, and the result says whether it changed anything. An entry for a
/// task the restored store holds no priority row of is recorded and
/// changes nothing.
///
/// # Errors
///
/// Returns [`PriorityError::Entry`] for an entry that does not read,
/// [`PriorityError::Code`] for an artefact hash out of its form, and
/// [`PriorityError::Store`] when a statement fails.
pub async fn replay(
    tx: &mut PgConnection,
    kind: EntryType,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, PriorityError> {
    let entry: Entry = serde_json::from_str(entry.get()).map_err(PriorityError::Entry)?;
    let (row_kind, pins) = match kind {
        EntryType::PriorityReset => ("reset", true),
        EntryType::PinClear => ("pin_clear", false),
        _ => return Err(PriorityError::Code),
    };
    let artefact_hash =
        hex::decode(&entry.artefact_hash).map_err(|_not_hex| PriorityError::Code)?;
    let applied = sqlx::query(
        "INSERT INTO worklist_priority (execution_id, task_execution_id, artefact_hash, \
           decision_record, pins, kind, journal_entry) \
         SELECT $1, $2, $3, $4, $5, $6, $7 \
         WHERE EXISTS (SELECT 1 FROM worklist_priority WHERE task_execution_id = $2)",
    )
    .bind(entry.execution)
    .bind(entry.task)
    .bind(&artefact_hash)
    .bind(&entry.decision_record)
    .bind(pins)
    .bind(row_kind)
    .bind(entry_hash.as_slice())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    Ok(applied > 0)
}
