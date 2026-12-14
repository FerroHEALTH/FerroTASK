// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! After a restore, the tasks the CDR shows done in the lost window
//! (`docs/architecture.md` section 25.1, step 4).
//!
//! Every commit FerroTASK makes stamps its entries with a commit key in
//! `ENTRY.workflow_id` whose task path is the item id and whose iteration is
//! the item execution's execution number (the commit key of `ferrotask-cdr`).
//! The recovery reads every key committed since the restore point and hands
//! them here as [`Recovered`] commits. A key
//! that names a task of an execution the restored store holds, still
//! `available` or `underway`, was done in the lost window: the task is
//! recorded as completed with the composition version it was committed in,
//! under [`Cause::Recovered`], so no performer is offered work already done.
//! The recovery runs in safe mode, before any task is offered. No
//! specification governs this: FerroTASK's own design.

use std::fmt;

use ferrotask_engine::history::{self, Attribution, EventRefusal, Header, Move};
use ferrotask_engine::lifecycle::{Cause, Commits, Item, Task, WorkedBy};
use sqlx::PgPool;

use crate::execution::Stored;
use crate::seal::Kek;
use crate::subject::{self, SubjectError};
use crate::transition::{self, Recording, Step, TransitionError};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::lexical::IdError;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::object_version_id::ObjectVersionId;
use openehr_base::v1_3::base_types::identification::uid_based_id::UidBasedId;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use uuid::Uuid;

/// The data category a recovered completion's event follows.
const DATA_CATEGORY: &str = "default";

/// The comment a recovered completion's event carries.
const COMMENT: &str = "recorded from the CDR after a restore";

/// A recovery of done tasks that failed; the next tick tries again.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DoneError {
    /// A read of the store failed.
    #[error("a done-task read failed")]
    Store(#[from] sqlx::Error),
    /// The subject key of an execution could not be opened.
    #[error(transparent)]
    Subject(#[from] SubjectError),
    /// The database clock read no instant.
    #[error("the database clock read no instant")]
    Clock,
    /// A completion was not recorded.
    #[error("a recovered completion was not recorded")]
    Transition(#[source] TransitionError<DecideError>),
}

/// Why the completion of one task was not built.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecideError {
    /// The item execution is a group or no longer open.
    #[error("the item execution is no open task")]
    NotOpen,
    /// The move or its event is refused.
    #[error(transparent)]
    Event(#[from] EventRefusal),
    /// The version uid is no `OBJECT_VERSION_ID`.
    #[error("the committed version is no OBJECT_VERSION_ID")]
    Version(#[source] IdError),
}

/// One task recorded as done.
#[derive(Clone, PartialEq, Eq)]
pub struct Done {
    /// The item execution.
    pub item_execution: Uuid,
    /// The work plan execution.
    pub execution: Uuid,
}

impl fmt::Debug for Done {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Done")
            .field("item_execution", &self.item_execution)
            .field("execution", &self.execution)
            .finish()
    }
}

/// One commit of a restore's lost window, by the task its key names.
#[derive(Clone, PartialEq, Eq)]
pub struct Recovered {
    /// The work plan execution.
    pub execution: Uuid,
    /// The item id, the key's task path.
    pub item_id: String,
    /// The item execution's execution number, the key's iteration.
    pub execution_number: i32,
    /// The composition version the CDR holds.
    pub version: String,
    /// The RM class of the entry that carries the key.
    pub entry_class: String,
}

impl fmt::Debug for Recovered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recovered")
            .field("execution", &self.execution)
            .field("item_id", &self.item_id)
            .field("execution_number", &self.execution_number)
            .finish_non_exhaustive()
    }
}

/// Records as completed, with the version found, every open task of a held
/// execution that `commits` name, and returns those recorded.
///
/// # Errors
///
/// Returns [`DoneError`] when the store or a subject key refuses; what was
/// recorded before it stays recorded, and a task already completed is not
/// open on the next call.
pub async fn record(
    pool: &PgPool,
    kek: &Kek,
    commits: &[Recovered],
) -> Result<Vec<Done>, DoneError> {
    let mut done = Vec::new();
    for commit in commits {
        let open: Option<(Uuid, i64, Option<Uuid>)> = sqlx::query_as(
            "SELECT i.item_execution_id, i.row_version, coalesce(i.key_id, w.key_id) \
             FROM item_execution i \
             JOIN work_plan_execution w ON w.execution_id = i.execution_id \
             WHERE i.execution_id = $1 AND i.item_id = $2 AND i.execution_number = $3 \
             AND NOT i.is_group AND i.state IN ('available', 'underway')",
        )
        .bind(commit.execution)
        .bind(&commit.item_id)
        .bind(commit.execution_number)
        .fetch_optional(pool)
        .await?;
        let Some((item_execution, row_version, key_id)) = open else {
            continue;
        };
        let subject = match key_id {
            Some(key_id) => subject::key_by_id(pool, key_id, kek).await?,
            None => None,
        };
        let recording = Recording {
            data_category: DATA_CATEGORY,
            subject: subject.as_ref(),
            service: None,
            keyring: None,
        };
        let micros: i64 =
            sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
                .fetch_one(pool)
                .await?;
        // NOTE: docs/architecture.md section 25.4: the event's time is the database clock's, as the scheduler's is.
        let now = Timestamp::from_microsecond(micros)
            .map_err(|_range| DoneError::Clock)?
            .to_zoned_datetime(TimeZone::UTC);
        transition::apply(pool, item_execution, row_version, recording, |stored| {
            completed(stored, commit, &now)
        })
        .await
        .map_err(DoneError::Transition)?;
        done.push(Done {
            item_execution,
            execution: commit.execution,
        });
    }
    Ok(done)
}

/// Builds the completion of the open task `stored` with the entry
/// `commit` names.
fn completed(
    stored: &Stored<ItemExecution>,
    commit: &Recovered,
    now: &ZonedDateTime,
) -> Result<Step, DecideError> {
    let ItemExecution::TaskExecution(task) = &stored.record else {
        return Err(DecideError::NotOpen);
    };
    let verb = match task.state {
        TaskState::Available => TaskTransition::Complete,
        TaskState::Underway => TaskTransition::Finish,
        _ => return Err(DecideError::NotOpen),
    };
    let entry = LocatableRef {
        namespace: "local".to_owned(),
        r#type: commit.entry_class.clone(),
        id: UidBasedId::ObjectVersionId(
            ObjectVersionId::try_from(commit.version.as_str()).map_err(DecideError::Version)?,
        ),
        path: None,
    };
    // NOTE: docs/architecture.md section 25.1, step 4: the key proves the task committed to the EHR; who worked it the CDR's audit names.
    let item = Item::Task(Task {
        worked_by: WorkedBy::Person,
        commits: Commits::ToEhr,
    });
    let header = Header::new(now, Attribution::system()).with_comment(COMMENT);
    let step = history::transition(
        &Move {
            item,
            from: &task.state,
            verb: &verb,
            cause: &Cause::Recovered,
        },
        &header,
        None,
    )?;
    let mut record = task.clone();
    record.state = step.to().clone();
    record.entries.get_or_insert_with(Vec::new).push(entry);
    let pending = step.event(header, &**task, &record)?;
    Ok(Step {
        record: ItemExecution::TaskExecution(record),
        events: vec![pending],
    })
}
