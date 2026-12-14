// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A `CHANGE_SET` of the REST binding, applied all or none and kept.
//!
//! A change set carries `create_execution` for several subjects,
//! `bulk_transition` and `bulk_assign` (PROC 2.0.0 draft, "REST binding
//! (ITS)", rule R4; "Worklist operations", rule W3).
//!
//! The members are applied in order in one transaction. A transition or an
//! allocation names a task with the row version its caller read and is
//! applied to a coordination task only ([`ferrotask_engine::bulk::admit`]),
//! under its own row version and its own subject's key; a creation runs [`executor::create_in`]. The
//! first member that is refused or stale rolls the whole set back and the
//! error names its position. Each member's record, with the record or
//! event it made, is kept sealed under its execution's subject key, so an
//! erasure removes it with the execution. The store's shape is our own
//! design over the draft's all-or-none rule.

use std::collections::BTreeMap;
use std::sync::Arc;

use ferrotask_engine::allocation::{Caller, Operation};
use ferrotask_engine::bulk::{self, BulkRefusal, Member};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::execution::Act;
use ferrotask_engine::perform::{self, Rights};
use ferrotask_engine::phase::Create;
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use sqlx::PgPool;
use uuid::Uuid;

use crate::allocation::{self, AllocationError, Request};
use crate::execution;
use crate::executor::task::Transitioning;
use crate::executor::{self, ExecutorError};
use crate::history;
use crate::seal::{SEAL_ALGORITHM, SealError, SubjectKey};
use crate::transition::Recording;
use crate::unit::{State, Unit};

/// The column a member's sealed record is bound to.
const COLUMN: &str = "change_set_member.record";

/// The allocation a member applies, chosen from the task and its
/// `PERFORMER_SPEC`.
pub type Choose<'a> = &'a (dyn Fn(&TaskExecution, Option<&PerformerSpec>) -> Operation + Sync);

/// What one member changes.
#[derive(Clone, Copy)]
pub enum Change<'a> {
    /// An `UPDATE_TASK_TRANSITION` of the task.
    Transition {
        /// The verb.
        verb: &'a TaskTransition,
        /// The caller's rights on the task.
        rights: Rights,
        /// The coded reason.
        reason: Option<&'a openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText>,
        /// The comment.
        comment: Option<&'a str>,
    },
    /// An `UPDATE_ALLOCATION` of the task.
    Allocation(Choose<'a>),
    /// A `CREATE_WORK_PLAN_EXECUTION`.
    Create(&'a Create<'a>),
}

impl std::fmt::Debug for Change<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Transition { .. } => "Transition",
            Self::Allocation(_) => "Allocation",
            Self::Create(_) => "Create",
        })
    }
}

/// One member of a change set.
#[derive(Clone, Copy)]
pub struct Applying<'a> {
    /// The task and the row version its caller read; `None` for a
    /// creation.
    pub target: Option<Member<Uuid>>,
    /// What it changes.
    pub change: Change<'a>,
    /// The key the member's execution is sealed under; `None` for a group
    /// subject's.
    pub subject: Option<&'a SubjectKey>,
    /// The `CHANGE_SET_MEMBER` as canonical JSON without its `result`,
    /// which the store keeps beside it.
    pub record: &'a str,
}

impl std::fmt::Debug for Applying<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Applying")
            .field("target", &self.target)
            .field("change", &self.change)
            .finish_non_exhaustive()
    }
}

/// The change set as a whole: its uid, the caller and the instant.
#[derive(Debug, Clone, Copy)]
pub struct Header<'a> {
    /// The change set's uid.
    pub uid: Uuid,
    /// The caller, its `actor`.
    pub actor: &'a PartyProxy,
    /// The caller of a transition or a creation.
    pub caller: &'a ferrotask_engine::execution::Caller,
    /// The caller of an allocation.
    pub allocator: &'a Caller,
    /// The instant it is applied, its `time`.
    pub at: &'a openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime,
    /// The same instant on the database clock.
    pub now: &'a ZonedDateTime,
    /// The data category the events' retention follows.
    pub data_category: &'a str,
    /// The `client_id` of FerroTASK's service identity.
    pub service: Option<&'a str>,
}

/// One member as it was applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// The work plan execution it changed or created.
    pub execution_id: Uuid,
    /// The record it created or the event it appended, as a
    /// `HIER_OBJECT_ID` value: an execution's uid, or the execution's uid
    /// and the event's sequence as `uid::sequence`.
    pub result: String,
}

/// Why a member was not applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MemberError {
    /// The task is no coordination task.
    #[error(transparent)]
    Refused(#[from] BulkRefusal),
    /// The transition was refused, the task was stale, or a read or write
    /// failed.
    #[error(transparent)]
    Transition(#[from] ExecutorError),
    /// The allocation was refused, the task was stale, or a read or write
    /// failed.
    #[error(transparent)]
    Allocation(#[from] AllocationError),
}

/// Reads the state of the execution that holds the task `item` and checks
/// that a change set admits the task.
async fn admitted(
    tx: &mut Unit<'_>,
    item: Uuid,
    subject: Option<&SubjectKey>,
) -> Result<Arc<State>, MemberError> {
    let stored = execution::item(tx, item, subject)
        .await
        .map_err(ExecutorError::from)?;
    let ItemExecution::TaskExecution(task) = &stored.record else {
        return Err(ExecutorError::NotATask.into());
    };
    let state = tx.state(stored.execution_id, subject).await?;
    let work = perform::work_of(&state.definition, &state.task_definitions, &task.item_id)
        .ok_or(ExecutorError::NotInDefinition)?;
    bulk::admit(&work)?;
    Ok(state)
}

/// A change set that applied nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ChangeSetError {
    /// The set is empty or names a task twice.
    #[error("the change set's members are refused")]
    List(#[source] BulkRefusal),
    /// The member at `index` was not applied, so no member was.
    #[error("member {index} of the change set was not applied")]
    Member {
        /// Its position.
        index: usize,
        /// Why.
        #[source]
        cause: Box<MemberError>,
    },
    /// A member's record could not be sealed or opened.
    #[error("a change set member's record could not be sealed or opened")]
    Seal(#[from] SealError),
    /// A stored record does not read.
    #[error("a change set's stored record does not read")]
    Record(#[from] serde_json::Error),
    /// The transaction could not begin, write or commit.
    #[error("the change set's transaction failed")]
    Store(#[from] sqlx::Error),
}

/// Applies `members` all or none and keeps them as the change set
/// `header` names.
///
/// # Errors
///
/// Returns [`ChangeSetError::List`] for no member or a task named twice,
/// [`ChangeSetError::Member`] naming the first member that is no
/// coordination task, is stale, or whose change is refused or fails, and
/// another [`ChangeSetError`] when the transaction fails; nothing is then
/// stored.
pub async fn apply<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    header: Header<'_>,
    members: &[Applying<'_>],
) -> Result<Vec<Applied>, ChangeSetError> {
    if members.is_empty() {
        return Err(ChangeSetError::List(BulkRefusal::Empty));
    }
    let targets: Vec<Member<Uuid>> = members.iter().filter_map(|member| member.target).collect();
    if !targets.is_empty() {
        bulk::members(&targets).map_err(ChangeSetError::List)?;
    }
    let mut tx = pool.begin().await?;
    let mut unit = Unit::new(&mut tx);
    let mut applied = Vec::with_capacity(members.len());
    for (index, member) in members.iter().enumerate() {
        let done =
            one(&mut unit, cdr, header, member)
                .await
                .map_err(|cause| ChangeSetError::Member {
                    index,
                    cause: Box::new(cause),
                })?;
        applied.push(done);
    }
    let actor = serde_json::to_string(header.actor)?;
    let count = i32::try_from(members.len()).unwrap_or(i32::MAX);
    sqlx::query(
        "INSERT INTO change_set (change_set_id, actor, applied_time, member_count) \
         VALUES ($1, $2::jsonb, $3, $4)",
    )
    .bind(header.uid)
    .bind(actor)
    .bind(&header.at.value)
    .bind(count)
    .execute(&mut *unit)
    .await?;
    for (position, (member, done)) in members.iter().zip(&applied).enumerate() {
        let member_id = crate::seal::random_id()?;
        let column = format!("{COLUMN}/{member_id}");
        let (clear, sealed, key_id, algorithm) = match member.subject {
            Some(key) => (
                None,
                Some(key.seal(&column, member.record.as_bytes())?),
                Some(key.key_id()),
                Some(SEAL_ALGORITHM),
            ),
            None => (Some(member.record), None, None, None),
        };
        sqlx::query(
            "INSERT INTO change_set_member (member_id, change_set_id, position, execution_id, \
             result, key_id, record, record_sealed, seal_algorithm) \
             VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb, $8, $9)",
        )
        .bind(member_id)
        .bind(header.uid)
        .bind(i32::try_from(position).unwrap_or(i32::MAX))
        .bind(done.execution_id)
        .bind(&done.result)
        .bind(key_id)
        .bind(clear)
        .bind(sealed)
        .bind(algorithm)
        .execute(&mut *unit)
        .await?;
    }
    tx.commit().await?;
    Ok(applied)
}

/// Applies one member in `tx`.
async fn one<C: CdrPort + Sync>(
    tx: &mut Unit<'_>,
    cdr: &C,
    header: Header<'_>,
    member: &Applying<'_>,
) -> Result<Applied, MemberError> {
    let recording = Recording {
        data_category: header.data_category,
        subject: member.subject,
        service: header.service,
        keyring: None,
    };
    let (target, change) = match (member.target, member.change) {
        (None, Change::Create(create)) => {
            executor::create_in(tx, create, recording).await?;
            let execution_id = execution::uuid(&create.uid).map_err(ExecutorError::from)?;
            return Ok(Applied {
                execution_id,
                result: execution_id.to_string(),
            });
        }
        (Some(target), change @ (Change::Transition { .. } | Change::Allocation(_))) => {
            (target, change)
        }
        _ => return Err(ExecutorError::NotATask.into()),
    };
    let state = admitted(tx, target.task, member.subject).await?;
    let execution_id = state.work_plan.execution_id;
    let before = history::last(tx, execution_id)
        .await
        .map_err(execution::ExecutionError::from)
        .map_err(ExecutorError::from)?
        .map_or(0, |head| head.seq);
    match change {
        Change::Transition {
            verb,
            rights,
            reason,
            comment,
        } => {
            executor::task::transition_in(
                tx,
                cdr,
                Transitioning {
                    task: target.task,
                    expected: target.preceding_version,
                    verb,
                    definition: &state.definition,
                    task_definitions: &state.task_definitions,
                    entries: Vec::new(),
                    rights,
                    comment: comment.map(str::to_owned),
                    act: Act {
                        caller: header.caller,
                        at: header.at,
                        reason,
                    },
                },
                recording,
            )
            .await?;
        }
        Change::Allocation(choose) => {
            allocation::apply_in(
                tx,
                target.task,
                target.preceding_version,
                recording,
                Request {
                    caller: header.allocator,
                    now: header.now,
                    lapse_after: None,
                },
                choose,
            )
            .await?;
        }
        Change::Create(_) => return Err(ExecutorError::NotATask.into()),
    }
    let sequence = before.checked_add(1).ok_or(ExecutorError::NotATask)?;
    Ok(Applied {
        execution_id,
        result: format!("{execution_id}::{sequence}"),
    })
}

/// A change set as stored: its header and the members a caller may read.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    /// The caller who applied it.
    pub actor: PartyProxy,
    /// When it was applied.
    pub time: String,
    /// Its number of members, those the caller may not read included.
    pub member_count: i32,
    /// The members opened, in position order, each the record as kept and
    /// its result.
    pub members: Vec<(String, String)>,
}

/// The columns of a `change_set_member` row.
type MemberRow = (
    Uuid,
    String,
    Option<Uuid>,
    Option<String>,
    Option<Vec<u8>>,
    Option<String>,
);

/// Reads the change set `uid` with the members whose key `keys` holds,
/// and the members sealed in the clear; `None` when there is no such set.
///
/// # Errors
///
/// Returns [`ChangeSetError::Seal`] for a record that does not open,
/// [`ChangeSetError::Record`] for one that does not read, and
/// [`ChangeSetError::Store`] when a read fails.
pub async fn read(
    pool: &PgPool,
    uid: Uuid,
    keys: &BTreeMap<Uuid, SubjectKey>,
) -> Result<Option<Stored>, ChangeSetError> {
    let header: Option<(String, String, i32)> = sqlx::query_as(
        "SELECT actor::text, applied_time, member_count FROM change_set WHERE change_set_id = $1",
    )
    .bind(uid)
    .fetch_optional(pool)
    .await?;
    let Some((actor, time, member_count)) = header else {
        return Ok(None);
    };
    let rows: Vec<MemberRow> = sqlx::query_as(
        "SELECT member_id, result, key_id, record::text, record_sealed, seal_algorithm \
         FROM change_set_member WHERE change_set_id = $1 ORDER BY position",
    )
    .bind(uid)
    .fetch_all(pool)
    .await?;
    let mut members = Vec::new();
    for (member_id, result, key_id, clear, sealed, algorithm) in rows {
        let record = match (clear, key_id, sealed, algorithm) {
            (Some(clear), None, None, None) => clear,
            (None, Some(key_id), Some(sealed), Some(algorithm)) => {
                // NOTE: docs/architecture.md section 11.1: a member of a patient the caller does not read is absent from the answer.
                let Some(key) = keys.get(&key_id) else {
                    continue;
                };
                let opened = key.open(&format!("{COLUMN}/{member_id}"), &algorithm, &sealed)?;
                String::from_utf8(opened.to_vec()).map_err(|_not_text| SealError::Open)?
            }
            _ => return Err(ChangeSetError::Seal(SealError::Open)),
        };
        members.push((record, result));
    }
    Ok(Some(Stored {
        actor: serde_json::from_str(&actor)?,
        time,
        member_count,
        members,
    }))
}

/// The subject keys the members of the change set `uid` are sealed under.
///
/// # Errors
///
/// Returns [`ChangeSetError::Store`] when the read fails.
pub async fn sealing_keys(pool: &PgPool, uid: Uuid) -> Result<Vec<Uuid>, ChangeSetError> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT key_id FROM change_set_member \
         WHERE change_set_id = $1 AND key_id IS NOT NULL ORDER BY key_id",
    )
    .bind(uid)
    .fetch_all(pool)
    .await?)
}
