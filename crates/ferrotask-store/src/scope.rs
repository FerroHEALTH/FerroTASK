// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The scopes of a work plan execution (`docs/architecture.md` sections 7.5
//! and 8.3).
//!
//! Every arm of an execution (a timer, a subscription, an expectation, a
//! proposal, a work item) belongs to exactly one live scope. [`open`] opens
//! a scope inside a live enclosing one, and [`leave`] leaves a scope and
//! every live scope inside it and disarms every timer and subscription armed
//! in them, in the caller's transaction, so the transition that causes the
//! exit, its history record and the disarming commit together. No arm
//! outlives its scope: the schema refuses an arm in a left scope and checks
//! at commit that a left scope holds no live scope and no armed arm. No
//! specification governs this: our own design.

use sqlx::PgConnection;
use uuid::Uuid;

/// The id of a scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScopeId(pub Uuid);

/// The id of a timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimerId(pub Uuid);

/// The id of a subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SubscriptionId(pub Uuid);

/// The id of a watch (`docs/architecture.md` section 9.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WatchId(pub Uuid);

/// The kind of an execution scope (section 7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ScopeKind {
    /// A task's execution, from its arrival or a `retry` or `redo` until it
    /// is terminal, replaced or enclosed in a left scope.
    TaskExecution,
    /// A branch of a parallel group or of a choice group.
    Branch,
    /// A group, until it ends or, with XOR logic, until its decision.
    Group,
    /// A task plan, from activation until it ends.
    TaskPlan,
    /// The work plan, from activation until it ends.
    WorkPlan,
}

impl ScopeKind {
    /// Returns the kind as the `scope` table names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TaskExecution => "task_execution",
            Self::Branch => "branch",
            Self::Group => "group",
            Self::TaskPlan => "task_plan",
            Self::WorkPlan => "work_plan",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "task_execution" => Self::TaskExecution,
            "branch" => Self::Branch,
            "group" => Self::Group,
            "task_plan" => Self::TaskPlan,
            "work_plan" => Self::WorkPlan,
            _ => return None,
        })
    }
}

/// A scope to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewScope<'a> {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The kind.
    pub kind: ScopeKind,
    /// The uid of the work plan, task plan or item execution record the
    /// scope belongs to; for a branch, its choice group's record.
    pub record: Uuid,
    /// The branch's id, for a branch scope alone.
    pub branch: Option<&'a str>,
    /// The enclosing scope; `None` only for the work plan's scope.
    pub enclosing: Option<ScopeId>,
}

/// A scope as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeRow {
    /// The scope's id.
    pub id: ScopeId,
    /// The kind.
    pub kind: ScopeKind,
    /// The uid of the record the scope belongs to.
    pub record: Uuid,
    /// The branch's id, for a branch scope.
    pub branch: Option<String>,
    /// The enclosing scope.
    pub enclosing: Option<ScopeId>,
    /// The decided branch of a group with XOR logic.
    pub decided_branch: Option<String>,
    /// The history sequence of the transaction that left it; `None` while
    /// live.
    pub left_at_seq: Option<i64>,
    /// The row version.
    pub row_version: i64,
}

/// A scope [`leave`] left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftScope {
    /// The scope's id.
    pub id: ScopeId,
    /// The kind.
    pub kind: ScopeKind,
    /// The uid of the record the scope belongs to.
    pub record: Uuid,
    /// The branch's id, for a branch scope.
    pub branch: Option<String>,
}

/// What [`leave`] did, for the caller's history record and notices
/// (Table A of section 7.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Left {
    /// The scope left and every live scope inside it, outermost first.
    pub scopes: Vec<LeftScope>,
    /// The timers disarmed, in id order.
    pub disarmed_timers: Vec<TimerId>,
    /// The subscriptions disarmed, in id order.
    pub disarmed_subscriptions: Vec<SubscriptionId>,
    /// The watches disarmed, in id order.
    pub disarmed_watches: Vec<WatchId>,
}

/// A scope operation that was not applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ScopeError {
    /// The scope does not exist.
    #[error("the scope does not exist")]
    NotFound,
    /// The scope's row version is not the one the caller expected.
    #[error("the scope changed under the caller")]
    Conflict {
        /// The row version the caller expected.
        expected: i64,
    },
    /// The scope, or the scope the operation needs live, is left.
    #[error("the scope is left")]
    Left,
    /// The scope is no group, so it takes no decision.
    #[error("only a group takes a decision")]
    NotAGroup,
    /// The group is decided already.
    #[error("the group is decided")]
    Decided,
    /// A stored row names a scope kind this build does not know.
    #[error("a scope row names the unknown kind {0:?}")]
    UnknownKind(String),
    /// A statement failed.
    #[error("a scope statement failed")]
    Store(#[source] sqlx::Error),
}

/// The SQLSTATE the schema raises for an arm in a left scope.
const CHECK_VIOLATION: &str = "23514";

/// Whether `error` is the schema's refusal of an arm or a scope in a left
/// scope, raised under the constraint `name`.
pub(crate) fn is_left_scope_refusal(error: &sqlx::Error, name: &str) -> bool {
    error.as_database_error().is_some_and(|database| {
        database.code().as_deref() == Some(CHECK_VIOLATION) && database.constraint() == Some(name)
    })
}

/// Opens the scope `new` in `tx`, and returns its id.
///
/// # Errors
///
/// Returns [`ScopeError::Left`] when the enclosing scope is left, or a
/// transaction leaving it commits first, and [`ScopeError::Store`] when a
/// statement fails, the enclosing scope belongs to another execution, or the
/// record or branch has a scope already.
pub async fn open(tx: &mut PgConnection, new: &NewScope<'_>) -> Result<ScopeId, ScopeError> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO scope (scope_id, execution_id, kind, record_uid, branch, enclosing_scope) \
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5) RETURNING scope_id",
    )
    .bind(new.execution_id)
    .bind(new.kind.name())
    .bind(new.record)
    .bind(new.branch)
    .bind(new.enclosing.map(|scope| scope.0))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        if is_left_scope_refusal(&error, "scope_in_live_scope") {
            ScopeError::Left
        } else {
            ScopeError::Store(error)
        }
    })?;
    Ok(ScopeId(id))
}

/// Records `branch` as the decision of the live group `group`, which the
/// caller read at row version `expected`, and returns the new row version.
///
/// # Errors
///
/// Returns [`ScopeError::NotFound`], [`ScopeError::NotAGroup`],
/// [`ScopeError::Left`], [`ScopeError::Decided`] or
/// [`ScopeError::Conflict`] for a group that cannot take it, and
/// [`ScopeError::Store`] when a statement fails.
pub async fn decide(
    tx: &mut PgConnection,
    group: ScopeId,
    expected: i64,
    branch: &str,
) -> Result<i64, ScopeError> {
    let row = locked(tx, group).await?;
    if row.kind != ScopeKind::Group {
        return Err(ScopeError::NotAGroup);
    }
    if row.left_at_seq.is_some() {
        return Err(ScopeError::Left);
    }
    if row.decided_branch.is_some() {
        return Err(ScopeError::Decided);
    }
    if row.row_version != expected {
        return Err(ScopeError::Conflict { expected });
    }
    let next = expected
        .checked_add(1)
        .ok_or(ScopeError::Conflict { expected })?;
    sqlx::query("UPDATE scope SET decided_branch = $1, row_version = $2 WHERE scope_id = $3")
        .bind(branch)
        .bind(next)
        .bind(group.0)
        .execute(&mut *tx)
        .await
        .map_err(ScopeError::Store)?;
    Ok(next)
}

/// Records `branch` in place of the branch the live choice group `group`
/// decided, read at row version `expected`, for a performer's override
/// before the chosen body has started, and returns its new row version.
///
/// # Errors
///
/// Returns [`ScopeError::NotAGroup`] for a scope of another kind,
/// [`ScopeError::Left`] for a group that has been left,
/// [`ScopeError::Conflict`] when the row version is not `expected` or the
/// group has decided no branch, and [`ScopeError::Store`] when a statement
/// fails.
pub async fn redecide(
    tx: &mut PgConnection,
    group: ScopeId,
    expected: i64,
    branch: &str,
) -> Result<i64, ScopeError> {
    let row = locked(tx, group).await?;
    if row.kind != ScopeKind::Group {
        return Err(ScopeError::NotAGroup);
    }
    if row.left_at_seq.is_some() {
        return Err(ScopeError::Left);
    }
    if row.row_version != expected || row.decided_branch.is_none() {
        return Err(ScopeError::Conflict { expected });
    }
    let next = expected
        .checked_add(1)
        .ok_or(ScopeError::Conflict { expected })?;
    sqlx::query("UPDATE scope SET decided_branch = $1, row_version = $2 WHERE scope_id = $3")
        .bind(branch)
        .bind(next)
        .bind(group.0)
        .execute(&mut *tx)
        .await
        .map_err(ScopeError::Store)?;
    Ok(next)
}

/// Records a change of the shape of the live group `group`.
///
/// The caller read it at row version `expected`; the new row version is
/// returned, so a second change made from the same read is refused
/// (`docs/architecture.md` section 7.4).
///
/// # Errors
///
/// Returns [`ScopeError::NotAGroup`] for a scope of another kind,
/// [`ScopeError::Left`] for a group that has been left,
/// [`ScopeError::Conflict`] when the row version is not `expected`, and
/// [`ScopeError::Store`] when a statement fails.
pub async fn touch(
    tx: &mut PgConnection,
    group: ScopeId,
    expected: i64,
) -> Result<i64, ScopeError> {
    let row = locked(tx, group).await?;
    if row.kind != ScopeKind::Group {
        return Err(ScopeError::NotAGroup);
    }
    if row.left_at_seq.is_some() {
        return Err(ScopeError::Left);
    }
    if row.row_version != expected {
        return Err(ScopeError::Conflict { expected });
    }
    let next = expected
        .checked_add(1)
        .ok_or(ScopeError::Conflict { expected })?;
    sqlx::query("UPDATE scope SET row_version = $1 WHERE scope_id = $2")
        .bind(next)
        .bind(group.0)
        .execute(&mut *tx)
        .await
        .map_err(ScopeError::Store)?;
    Ok(next)
}

/// Leaves `scope` and every live scope inside it, and disarms their arms.
///
/// The caller read `scope` at row version `expected`; `history_seq` is the
/// sequence of the history record its transaction appended, which every
/// left scope records. Every timer and subscription armed in the left
/// scopes is disarmed in `tx`.
///
/// The scopes are written level by level, each level before its children
/// are read, so a scope a concurrent transaction opens inside one of them
/// either commits first and is found, or waits on the row lock and is then
/// refused. A timer a scheduler has claimed is not disarmed: the claim and
/// the leave serialise on the timer's row lock, and the claimed timer fires
/// in the claim's transaction.
///
/// # Errors
///
/// Returns [`ScopeError::NotFound`], [`ScopeError::Left`] or
/// [`ScopeError::Conflict`] for a scope that cannot be left, and
/// [`ScopeError::Store`] when a statement fails.
pub async fn leave(
    tx: &mut PgConnection,
    scope: ScopeId,
    expected: i64,
    history_seq: i64,
) -> Result<Left, ScopeError> {
    let row = locked(tx, scope).await?;
    if row.left_at_seq.is_some() {
        return Err(ScopeError::Left);
    }
    if row.row_version != expected {
        return Err(ScopeError::Conflict { expected });
    }
    let mut left = Left::default();
    let mut level = vec![row.id];
    while !level.is_empty() {
        let ids: Vec<Uuid> = level.iter().map(|scope| scope.0).collect();
        let written: Vec<(Uuid, String, Uuid, Option<String>)> = sqlx::query_as(
            "UPDATE scope SET left_at_seq = $1, row_version = row_version + 1 \
             WHERE scope_id = ANY($2) AND left_at_seq IS NULL \
             RETURNING scope_id, kind, record_uid, branch",
        )
        .bind(history_seq)
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(ScopeError::Store)?;
        let mut written = written
            .into_iter()
            .map(|(id, kind, record, branch)| {
                ScopeKind::from_name(&kind)
                    .map(|kind| LeftScope {
                        id: ScopeId(id),
                        kind,
                        record,
                        branch,
                    })
                    .ok_or(ScopeError::UnknownKind(kind))
            })
            .collect::<Result<Vec<_>, _>>()?;
        written.sort_by(|a, b| (a.record, &a.branch, a.id).cmp(&(b.record, &b.branch, b.id)));
        left.scopes.extend(written);
        let children: Vec<Uuid> = sqlx::query_scalar(
            "SELECT scope_id FROM scope WHERE enclosing_scope = ANY($1) AND left_at_seq IS NULL \
             ORDER BY scope_id",
        )
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(ScopeError::Store)?;
        level = children.into_iter().map(ScopeId).collect();
    }
    let all: Vec<Uuid> = left.scopes.iter().map(|scope| scope.id.0).collect();
    let timers: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE timer SET disarmed_at = clock_timestamp() \
         WHERE scope_id = ANY($1) AND fired_at IS NULL AND claimed_at IS NULL AND disarmed_at IS NULL \
         RETURNING timer_id",
    )
    .bind(&all)
    .fetch_all(&mut *tx)
    .await
    .map_err(ScopeError::Store)?;
    let subscriptions: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE subscription SET disarmed_at = clock_timestamp() \
         WHERE scope_id = ANY($1) AND disarmed_at IS NULL RETURNING subscription_id",
    )
    .bind(&all)
    .fetch_all(&mut *tx)
    .await
    .map_err(ScopeError::Store)?;
    left.disarmed_timers = timers.into_iter().map(TimerId).collect();
    left.disarmed_timers.sort();
    let watches: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE watch SET disarmed_at = clock_timestamp() \
         WHERE scope_id = ANY($1) AND disarmed_at IS NULL RETURNING watch_id",
    )
    .bind(&all)
    .fetch_all(&mut *tx)
    .await
    .map_err(ScopeError::Store)?;
    left.disarmed_subscriptions = subscriptions.into_iter().map(SubscriptionId).collect();
    left.disarmed_subscriptions.sort();
    left.disarmed_watches = watches.into_iter().map(WatchId).collect();
    left.disarmed_watches.sort();
    Ok(left)
}

/// A scope the caller read, with the row version it read it at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Read {
    /// The scope.
    pub scope: ScopeId,
    /// The row version the caller read.
    pub expected: i64,
}

/// What [`choose`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    /// The group's new row version.
    pub row_version: i64,
    /// What leaving each unchosen branch's scope did, in the order given.
    pub left: Vec<Left>,
}

/// Records `branch` as the choice of the live choice group `group` and
/// leaves the scopes of its `unchosen` branches, in `tx`.
///
/// A choice decides once: the group's row lock and row version refuse a
/// second or concurrent choice, and the unchosen branches' armed events are
/// disarmed in the choice's transaction (PROC 2.0.0 draft, "Aggregate
/// state"). `history_seq` is the sequence of the transaction's history
/// record.
///
/// # Errors
///
/// Returns the [`ScopeError`] of [`decide`] for the group and of [`leave`]
/// for a branch scope; the caller's transaction then fails and nothing is
/// stored.
pub async fn choose(
    tx: &mut PgConnection,
    group: Read,
    branch: &str,
    unchosen: &[Read],
    history_seq: i64,
) -> Result<Chosen, ScopeError> {
    let row_version = decide(tx, group.scope, group.expected, branch).await?;
    let mut left = Vec::with_capacity(unchosen.len());
    for branch in unchosen {
        left.push(leave(tx, branch.scope, branch.expected, history_seq).await?);
    }
    Ok(Chosen { row_version, left })
}

/// Reads the scopes of `execution_id`, live and left, in the order they
/// were opened.
///
/// # Errors
///
/// Returns [`ScopeError::UnknownKind`] for a row of a kind this build does
/// not know and [`ScopeError::Store`] when a statement fails.
pub async fn scopes(
    tx: &mut PgConnection,
    execution_id: Uuid,
) -> Result<Vec<ScopeRow>, ScopeError> {
    let rows: Vec<StoredScope> = sqlx::query_as(
        "SELECT scope_id, kind, record_uid, branch, enclosing_scope, decided_branch, left_at_seq, row_version \
         FROM scope WHERE execution_id = $1 ORDER BY opened_at, scope_id",
    )
    .bind(execution_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(ScopeError::Store)?;
    rows.into_iter().map(scope_row).collect()
}

/// Reads the live scope of the record `record` of `execution_id`, not a
/// branch's, if it has one.
///
/// # Errors
///
/// Returns [`ScopeError::UnknownKind`] for a row of a kind this build does
/// not know and [`ScopeError::Store`] when a statement fails.
pub async fn live_of(
    tx: &mut PgConnection,
    execution_id: Uuid,
    record: Uuid,
) -> Result<Option<ScopeRow>, ScopeError> {
    let row: Option<StoredScope> = sqlx::query_as(
        "SELECT scope_id, kind, record_uid, branch, enclosing_scope, decided_branch, left_at_seq, row_version \
         FROM scope WHERE execution_id = $1 AND record_uid = $2 AND branch IS NULL \
           AND left_at_seq IS NULL",
    )
    .bind(execution_id)
    .bind(record)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ScopeError::Store)?;
    row.map(scope_row).transpose()
}

/// Reads the live branch scopes of the choice group record `record` of
/// `execution_id`, in the order they were opened.
///
/// # Errors
///
/// Returns [`ScopeError::UnknownKind`] for a row of a kind this build does
/// not know and [`ScopeError::Store`] when a statement fails.
pub async fn branches_of(
    tx: &mut PgConnection,
    execution_id: Uuid,
    record: Uuid,
) -> Result<Vec<ScopeRow>, ScopeError> {
    let rows: Vec<StoredScope> = sqlx::query_as(
        "SELECT scope_id, kind, record_uid, branch, enclosing_scope, decided_branch, left_at_seq, row_version \
         FROM scope WHERE execution_id = $1 AND record_uid = $2 AND kind = 'branch' \
           AND left_at_seq IS NULL ORDER BY opened_at, scope_id",
    )
    .bind(execution_id)
    .bind(record)
    .fetch_all(&mut *tx)
    .await
    .map_err(ScopeError::Store)?;
    rows.into_iter().map(scope_row).collect()
}

/// Returns the live scope of the branch `branch` of the choice group record
/// `record`, opened inside the group's live scope when it has none yet
/// (`docs/architecture.md` section 7.5).
///
/// # Errors
///
/// Returns [`ScopeError::NotFound`] when the group has no live scope, and
/// the errors of [`open`] and [`branches_of`].
pub async fn branch(
    tx: &mut PgConnection,
    execution_id: Uuid,
    record: Uuid,
    branch: &str,
) -> Result<ScopeId, ScopeError> {
    if let Some(live) = branches_of(tx, execution_id, record)
        .await?
        .into_iter()
        .find(|row| row.branch.as_deref() == Some(branch))
    {
        return Ok(live.id);
    }
    let group = live_of(tx, execution_id, record)
        .await?
        .ok_or(ScopeError::NotFound)?;
    open(
        tx,
        &NewScope {
            execution_id,
            kind: ScopeKind::Branch,
            record,
            branch: Some(branch),
            enclosing: Some(group.id),
        },
    )
    .await
}

/// The scope `scope`, locked for the caller's transaction.
///
/// The lock is `FOR NO KEY UPDATE`: it excludes the `FOR SHARE` an arm and
/// a scope opened inside take, so they wait for a leave, and admits the
/// `FOR KEY SHARE` of a timer's foreign key check, so a claim firing in the
/// scope commits while a leave waits on its timer instead of deadlocking.
async fn locked(tx: &mut PgConnection, scope: ScopeId) -> Result<ScopeRow, ScopeError> {
    let row: Option<StoredScope> = sqlx::query_as(
        "SELECT scope_id, kind, record_uid, branch, enclosing_scope, decided_branch, left_at_seq, row_version \
         FROM scope WHERE scope_id = $1 FOR NO KEY UPDATE",
    )
    .bind(scope.0)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ScopeError::Store)?;
    scope_row(row.ok_or(ScopeError::NotFound)?)
}

/// A `scope` row as read.
type StoredScope = (
    Uuid,
    String,
    Uuid,
    Option<String>,
    Option<Uuid>,
    Option<String>,
    Option<i64>,
    i64,
);

/// The [`ScopeRow`] of a stored row.
fn scope_row(stored: StoredScope) -> Result<ScopeRow, ScopeError> {
    let (id, kind, record, branch, enclosing, decided_branch, left_at_seq, row_version) = stored;
    let kind = ScopeKind::from_name(&kind).ok_or(ScopeError::UnknownKind(kind))?;
    Ok(ScopeRow {
        id: ScopeId(id),
        kind,
        record,
        branch,
        enclosing: enclosing.map(ScopeId),
        decided_branch,
        left_at_seq,
        row_version,
    })
}
