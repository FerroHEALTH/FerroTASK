// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `bulk_transition` and `bulk_assign` through the store (PROC 2.0.0
//! draft, "Worklist operations", rule W3; `docs/architecture.md` section
//! 7.7).
//!
//! A bulk operation is a list of members, each a task execution with the
//! row version its caller read (a `CHANGE_SET_MEMBER`'s `target` and
//! `preceding_version`). It is one transaction: each member is checked to
//! be a coordination task ([`ferrotask_engine::bulk::admit`]) and applied
//! as the single operation, [`crate::executor::transition_in`] or
//! [`crate::allocation::apply_in`], under its own row version and its own
//! subject's key. The first member that is refused or stale rolls the
//! whole list back, and the error names its position, so nothing is
//! applied; otherwise every member's new row version and history head come
//! back in list order. The shape follows the `CHANGE_SET` of FerroTASK's
//! REST binding, so a route over it stays thin. The batching is our own
//! design over the draft's all-or-none rule.

use ferrotask_engine::allocation::{Caller, Match, Operation};
use ferrotask_engine::bulk::{self, BulkRefusal, Member};
use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::execution::Act;
use ferrotask_engine::perform::{self, Rights};
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

use crate::allocation::{self, AllocationError, Request};
use crate::execution;
use crate::executor::{self, ExecutorError, Transitioning};
use crate::history::Head;
use crate::seal::SubjectKey;
use crate::transition::Recording;
use crate::unit::{State, Unit};

/// One member of a bulk operation: the task, the row version its caller
/// read, and the key of the task's subject.
#[derive(Clone, Copy)]
pub struct Item<'a> {
    /// The task execution and the row version read.
    pub member: Member<Uuid>,
    /// The key the task's records are sealed under; `None` for a record
    /// that names no subject.
    pub subject: Option<&'a SubjectKey>,
}

impl std::fmt::Debug for Item<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Item")
            .field("member", &self.member)
            .finish_non_exhaustive()
    }
}

/// How the events of a bulk operation are recorded.
#[derive(Debug, Clone, Copy)]
pub struct Recorded<'a> {
    /// The data category their retention follows.
    pub data_category: &'a str,
    /// The `client_id` of FerroTASK's service identity, which names a
    /// record the engine creates after a move.
    pub service: Option<&'a str>,
}

impl<'a> Recorded<'a> {
    const fn of(self, subject: Option<&'a SubjectKey>) -> Recording<'a> {
        Recording {
            data_category: self.data_category,
            subject,
            service: self.service,
            keyring: None,
        }
    }
}

/// One member as it was applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done {
    /// The task execution.
    pub task: Uuid,
    /// Its new row version.
    pub row_version: i64,
    /// The history head the member's events made.
    pub head: Head,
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

/// A bulk operation that applied nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BulkError {
    /// The list is empty or names a task twice.
    #[error("the bulk operation's list is refused")]
    List(#[source] BulkRefusal),
    /// The member at `index` was not applied, so no member was.
    #[error("member {index} of the bulk operation was not applied")]
    Member {
        /// Its position in the list.
        index: usize,
        /// The task it names.
        task: Uuid,
        /// Why.
        #[source]
        cause: Box<MemberError>,
    },
    /// The transaction could not begin or commit.
    #[error("the bulk operation's transaction failed")]
    Store(#[source] sqlx::Error),
}

/// Reads the state of the execution that holds the task `item` and checks
/// that a bulk operation admits the task.
pub(crate) async fn admitted(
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

/// What a `bulk_transition` applies to each member.
#[derive(Debug, Clone)]
pub struct BulkTransition<'a> {
    /// The verb.
    pub verb: &'a TaskTransition,
    /// The caller's rights on the tasks.
    pub rights: Rights,
    /// The caller's comment.
    pub comment: Option<String>,
    /// Who moves them, when and with what coded reason.
    pub act: Act<'a>,
}

/// Applies `bulk_transition` to `items`, all or none.
///
/// # Errors
///
/// Returns [`BulkError::List`] for an empty list or a task named twice,
/// [`BulkError::Member`] naming the first member that is no coordination
/// task, is stale, or whose transition is refused or fails, and
/// [`BulkError::Store`] when the transaction fails; nothing is then
/// stored.
pub async fn bulk_transition<C: CdrPort + Sync>(
    pool: &PgPool,
    cdr: &C,
    items: &[Item<'_>],
    transition: &BulkTransition<'_>,
    recorded: Recorded<'_>,
) -> Result<Vec<Done>, BulkError> {
    check(items)?;
    let mut tx = pool.begin().await.map_err(BulkError::Store)?;
    let mut unit = Unit::new(&mut tx);
    let mut done = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let task = item.member.task;
        let applied = async {
            let state = admitted(&mut unit, task, item.subject).await?;
            Ok::<_, MemberError>(
                executor::transition_in(
                    &mut unit,
                    cdr,
                    Transitioning {
                        task,
                        expected: item.member.preceding_version,
                        verb: transition.verb,
                        definition: &state.definition,
                        task_definitions: &state.task_definitions,
                        entries: Vec::new(),
                        rights: transition.rights,
                        comment: transition.comment.clone(),
                        act: transition.act.clone(),
                    },
                    recorded.of(item.subject),
                )
                .await?,
            )
        }
        .await
        .map_err(|cause| BulkError::Member {
            index,
            task,
            cause: Box::new(cause),
        })?;
        done.push(Done {
            task,
            row_version: applied.row_version,
            head: applied.head,
        });
    }
    tx.commit().await.map_err(BulkError::Store)?;
    Ok(done)
}

/// What a `bulk_assign` applies to each member: the new owner, and who
/// assigns.
#[derive(Clone, Copy)]
pub struct BulkAssign<'a> {
    /// The new owner.
    pub party: &'a PartyProxy,
    /// Whether the owner matches a task's `PERFORMER_SPEC`.
    pub matches: &'a (dyn Fn(Option<&PerformerSpec>) -> Match + Sync),
    /// Who assigns.
    pub caller: &'a Caller,
    /// The instant of the act, the database clock's.
    pub now: &'a ZonedDateTime,
}

impl std::fmt::Debug for BulkAssign<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BulkAssign").finish_non_exhaustive()
    }
}

/// Applies `bulk_assign` to `items`, all or none: `assign` to a task with
/// no owner and `reassign` to one with an owner (PROC 2.0.0 draft,
/// "Worklist operations").
///
/// # Errors
///
/// Returns [`BulkError::List`] for an empty list or a task named twice,
/// [`BulkError::Member`] naming the first member that is no coordination
/// task, is stale, or whose allocation is refused or fails, and
/// [`BulkError::Store`] when the transaction fails; nothing is then
/// stored.
pub async fn bulk_assign(
    pool: &PgPool,
    items: &[Item<'_>],
    assign: BulkAssign<'_>,
    recorded: Recorded<'_>,
) -> Result<Vec<Done>, BulkError> {
    check(items)?;
    let mut tx = pool.begin().await.map_err(BulkError::Store)?;
    let mut unit = Unit::new(&mut tx);
    let mut done = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let task = item.member.task;
        let allocated = async {
            admitted(&mut unit, task, item.subject).await?;
            Ok::<_, MemberError>(
                allocation::apply_in(
                    &mut unit,
                    task,
                    item.member.preceding_version,
                    recorded.of(item.subject),
                    Request {
                        caller: assign.caller,
                        now: assign.now,
                        lapse_after: None,
                    },
                    |task, performer| {
                        let party = assign.party.clone();
                        let matches = (assign.matches)(performer);
                        if task.owner.is_some() {
                            Operation::Reassign { party, matches }
                        } else {
                            Operation::Assign { party, matches }
                        }
                    },
                )
                .await?,
            )
        }
        .await
        .map_err(|cause| BulkError::Member {
            index,
            task,
            cause: Box::new(cause),
        })?;
        done.push(Done {
            task,
            row_version: allocated.row_version,
            head: allocated.head,
        });
    }
    tx.commit().await.map_err(BulkError::Store)?;
    Ok(done)
}

/// Checks the list of `items`.
fn check(items: &[Item<'_>]) -> Result<(), BulkError> {
    let members: Vec<Member<Uuid>> = items.iter().map(|item| item.member).collect();
    bulk::members(&members).map_err(BulkError::List)
}
