// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The watch index of the PROC 2.0.0 draft, "Data requirements and change
//! detection" (`docs/architecture.md` section 9.3).
//!
//! A watch names the EHR a variable is read against, by the random id of
//! its `subject_key` row, and the archetype id, and optionally the
//! template id, of one requirement of the variable. It is armed in the live
//! scope of the item that needs it and disarmed when that scope is left
//! (`scope::leave`), so the watches in force stay bounded by the open items.
//! [`matching`] finds the live watches a change concerns with one lookup
//! across every execution, by the EHR's index under every retained lookup
//! key and the archetype ids of the changed composition's template, and
//! [`note`] records that a watched variable is to be read again, once per
//! watch and contribution, since the feed delivers at least once. [`due`]
//! lists the variables of an execution to read again, by a pending re-read
//! or by a watch whose newest entry has passed its currency ([`mark`]), and
//! [`settle`] removes the re-reads a read answered. No specification
//! governs the storage: our own design.

use ferrotask_engine::arm::RecordTimers;
use ferrotask_engine::change::arming;
use ferrotask_engine::phase;
use jiff::Timestamp;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::{self, ExecutionError};
use crate::executor::ExecutorError;
use crate::scope::{self, ScopeId, WatchId, is_left_scope_refusal};
use crate::seal::SubjectKey;

/// A watch to arm.
#[derive(Debug, Clone)]
pub struct NewWatch<'a> {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The live scope of the item that needs the variable (section 7.5).
    pub scope: ScopeId,
    /// The `subject_key` id of the EHR the variable is read against.
    pub key_id: Uuid,
    /// The requirement's archetype id.
    pub archetype_id: &'a str,
    /// The requirement's template id, when it names one.
    pub template_id: Option<&'a str>,
    /// The variable read again on a matching change.
    pub variable: &'a str,
}

/// A live watch a change matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watched {
    /// The watch.
    pub id: WatchId,
    /// Its work plan execution.
    pub execution_id: Uuid,
    /// The scope it is armed in.
    pub scope: ScopeId,
    /// The variable read again.
    pub variable: String,
}

/// A watched variable to read again, recorded by [`note`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reread {
    /// The watch that matched.
    pub watch: WatchId,
    /// The variable read again.
    pub variable: String,
    /// The contribution that changed the record.
    pub contribution: String,
}

/// A watch operation that was not applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WatchError {
    /// The scope is left, or a transaction leaving it committed first.
    #[error("the scope is left")]
    ScopeLeft,
    /// A statement failed.
    #[error("a watch statement failed")]
    Store(#[source] sqlx::Error),
}

/// Arms `watch` in `tx`, and returns its id.
///
/// # Errors
///
/// Returns [`WatchError::ScopeLeft`] when the scope is left, and
/// [`WatchError::Store`] when a statement fails, the scope belongs to
/// another execution or the key names no subject.
pub async fn arm(tx: &mut PgConnection, watch: &NewWatch<'_>) -> Result<WatchId, WatchError> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO watch (watch_id, execution_id, scope_id, key_id, archetype_id, template_id, variable) \
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6) RETURNING watch_id",
    )
    .bind(watch.execution_id)
    .bind(watch.scope.0)
    .bind(watch.key_id)
    .bind(watch.archetype_id)
    .bind(watch.template_id)
    .bind(watch.variable)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        if is_left_scope_refusal(&error, "watch_in_live_scope") {
            WatchError::ScopeLeft
        } else {
            WatchError::Store(error)
        }
    })?;
    Ok(WatchId(id))
}

/// Returns the live watches of the EHR whose index under some retained
/// lookup key is one of `ehr_indexes` that name one of `archetype_ids`,
/// and no template or `template_id`, in watch id order.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the read fails.
pub async fn matching(
    tx: &mut PgConnection,
    ehr_indexes: &[Vec<u8>],
    archetype_ids: &[String],
    template_id: Option<&str>,
) -> Result<Vec<Watched>, WatchError> {
    if archetype_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(Uuid, Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT w.watch_id, w.execution_id, w.scope_id, w.variable FROM watch w \
         JOIN subject_key k ON k.key_id = w.key_id \
         WHERE k.ehr_index = ANY($1) AND w.archetype_id = ANY($2) AND w.disarmed_at IS NULL \
           AND (w.template_id IS NULL OR w.template_id = $3) \
         ORDER BY w.watch_id",
    )
    .bind(ehr_indexes)
    .bind(archetype_ids)
    .bind(template_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(WatchError::Store)?;
    Ok(rows
        .into_iter()
        .map(|(id, execution_id, scope, variable)| Watched {
            id: WatchId(id),
            execution_id,
            scope: ScopeId(scope),
            variable,
        })
        .collect())
}

/// Records in `tx` that `watched` is to be read again for the commit of
/// `contribution` at `committed_at` (RFC 3339), and returns whether it was
/// new: the same watch and contribution are recorded once.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the write fails or `committed_at` is
/// no instant.
pub async fn note(
    tx: &mut PgConnection,
    watched: &Watched,
    contribution: &str,
    committed_at: Option<&str>,
) -> Result<bool, WatchError> {
    let written = sqlx::query(
        "INSERT INTO watch_reread (watch_id, execution_id, contribution, committed_at) \
         VALUES ($1, $2, $3, $4::timestamptz) ON CONFLICT (watch_id, contribution) DO NOTHING",
    )
    .bind(watched.id.0)
    .bind(watched.execution_id)
    .bind(contribution)
    .bind(committed_at)
    .execute(&mut *tx)
    .await
    .map_err(WatchError::Store)?;
    Ok(written.rows_affected() == 1)
}

/// Returns the variables of `execution_id` to read again, in the order
/// they were recorded.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the read fails.
pub async fn rereads(
    connection: &mut PgConnection,
    execution_id: Uuid,
) -> Result<Vec<Reread>, WatchError> {
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT r.watch_id, w.variable, r.contribution FROM watch_reread r \
         JOIN watch w ON w.watch_id = r.watch_id \
         WHERE r.execution_id = $1 ORDER BY r.noted_at, r.watch_id, r.contribution",
    )
    .bind(execution_id)
    .fetch_all(&mut *connection)
    .await
    .map_err(WatchError::Store)?;
    Ok(rows
        .into_iter()
        .map(|(watch, variable, contribution)| Reread {
            watch: WatchId(watch),
            variable,
            contribution,
        })
        .collect())
}

/// Returns how many watches are live, across every execution.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the read fails.
pub async fn live(connection: &mut PgConnection) -> Result<i64, WatchError> {
    sqlx::query_scalar("SELECT count(*) FROM watch WHERE disarmed_at IS NULL")
        .fetch_one(&mut *connection)
        .await
        .map_err(WatchError::Store)
}

/// One live watch of a variable that is due, with what it matches on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueWatch {
    /// The watch.
    pub id: WatchId,
    /// The requirement's archetype id.
    pub archetype_id: String,
    /// The requirement's template id, when it names one.
    pub template_id: Option<String>,
}

/// A watched variable of one execution to read again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    /// The variable.
    pub variable: String,
    /// The scope its watches are armed in.
    pub scope: ScopeId,
    /// Every live watch of the variable in that scope.
    pub watches: Vec<DueWatch>,
    /// The pending re-reads, in the order they were recorded.
    pub rereads: Vec<Reread>,
    /// Whether a watch's newest entry has passed its currency.
    pub stale: bool,
}

/// Returns the watched variables of `execution_id` to read again at
/// `now`: each with a pending re-read or a live watch whose `stale_at` is
/// before `now`, by variable and scope.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the read fails.
pub async fn due(
    connection: &mut PgConnection,
    execution_id: Uuid,
    now: Timestamp,
) -> Result<Vec<Due>, WatchError> {
    type Row = (String, Uuid, Uuid, String, Option<String>, bool);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT w.variable, w.scope_id, w.watch_id, w.archetype_id, w.template_id,                 coalesce(w.stale_at < timestamptz 'epoch' + $2 * interval '1 microsecond', false)          FROM watch w          WHERE w.execution_id = $1 AND w.disarmed_at IS NULL AND (w.variable, w.scope_id) IN (            SELECT d.variable, d.scope_id FROM watch d WHERE d.execution_id = $1              AND d.disarmed_at IS NULL              AND (d.stale_at < timestamptz 'epoch' + $2 * interval '1 microsecond' OR EXISTS (SELECT FROM watch_reread r WHERE r.watch_id = d.watch_id)))          ORDER BY w.variable, w.scope_id, w.watch_id",
    )
    .bind(execution_id)
    .bind(now.as_microsecond())
    .fetch_all(&mut *connection)
    .await
    .map_err(WatchError::Store)?;
    let pending = rereads(connection, execution_id).await?;
    let mut due: Vec<Due> = Vec::new();
    for (variable, scope, watch, archetype_id, template_id, stale) in rows {
        let one = DueWatch {
            id: WatchId(watch),
            archetype_id,
            template_id,
        };
        match due.last_mut() {
            Some(last) if last.variable == variable && last.scope.0 == scope => {
                last.stale |= stale;
                last.watches.push(one);
            }
            _ => due.push(Due {
                variable,
                scope: ScopeId(scope),
                watches: vec![one],
                rereads: Vec::new(),
                stale,
            }),
        }
    }
    for entry in &mut due {
        entry.rereads = pending
            .iter()
            .filter(|reread| entry.watches.iter().any(|watch| watch.id == reread.watch))
            .cloned()
            .collect();
    }
    Ok(due)
}

/// Returns up to `limit` work plan executions with a watched variable to
/// read again at `now`, each with the subject key its watches are keyed by,
/// oldest pending re-read first.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the read fails.
pub async fn executions_due(
    connection: &mut PgConnection,
    now: Timestamp,
    limit: i64,
) -> Result<Vec<(Uuid, Uuid)>, WatchError> {
    sqlx::query_as(
        "SELECT w.execution_id, min(w.key_id::text)::uuid FROM watch w \
         LEFT JOIN watch_reread r ON r.watch_id = w.watch_id \
         WHERE w.disarmed_at IS NULL \
           AND (r.watch_id IS NOT NULL \
                OR w.stale_at < timestamptz 'epoch' + $1 * interval '1 microsecond') \
         GROUP BY w.execution_id ORDER BY min(r.committed_at) NULLS LAST, w.execution_id \
         LIMIT $2",
    )
    .bind(now.as_microsecond())
    .bind(limit)
    .fetch_all(&mut *connection)
    .await
    .map_err(WatchError::Store)
}

/// Removes in `tx` the pending re-reads `answered`, which a read of their
/// variable answered; a re-read recorded after that read stays.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the write fails.
pub async fn settle(tx: &mut PgConnection, answered: &[Reread]) -> Result<(), WatchError> {
    for reread in answered {
        sqlx::query("DELETE FROM watch_reread WHERE watch_id = $1 AND contribution = $2")
            .bind(reread.watch.0)
            .bind(&reread.contribution)
            .execute(&mut *tx)
            .await
            .map_err(WatchError::Store)?;
    }
    Ok(())
}

/// Sets in `tx` the instant `watch`'s newest entry passes its currency;
/// `None` when no entry will.
///
/// # Errors
///
/// Returns [`WatchError::Store`] when the write fails.
pub async fn mark(
    tx: &mut PgConnection,
    watch: WatchId,
    stale_at: Option<Timestamp>,
) -> Result<(), WatchError> {
    sqlx::query(
        "UPDATE watch SET stale_at = timestamptz 'epoch' + $2 * interval '1 microsecond' \
         WHERE watch_id = $1",
    )
    .bind(watch.0)
    .bind(stale_at.map(Timestamp::as_microsecond))
    .execute(&mut *tx)
    .await
    .map_err(WatchError::Store)?;
    Ok(())
}

/// Arms in `tx` the watches each record of `items` needs, in that record's
/// live scope, keyed by the subject key `key` the execution's records are
/// sealed under (PROC 2.0.0 draft, "Data requirements and change
/// detection": a watch is added when the item that needs it is reached).
///
/// A record of an execution that names no subject key reads no EHR, so it
/// arms nothing.
///
/// # Errors
///
/// Returns [`ExecutorError::Arming`] for a waiting condition that does not
/// compile or a refresh policy outside its set,
/// [`ExecutorError::Watch`] when a watch is not armed, and another
/// [`ExecutorError`] when a scope cannot be read.
pub(crate) async fn arm_reached(
    tx: &mut PgConnection,
    execution_id: Uuid,
    definition: &WorkPlan,
    items: &[ItemExecution],
    key: Option<&SubjectKey>,
) -> Result<(), ExecutorError> {
    let Some(key) = key else {
        return Ok(());
    };
    for item in items {
        let (uid, item_id) = match item {
            ItemExecution::GroupExecution(group) => (&group.uid, &group.item_id),
            ItemExecution::TaskExecution(task) => (&task.uid, &task.item_id),
        };
        let Some(planned) = phase::plan_item(definition, item_id) else {
            continue;
        };
        let armings = arming::arming(definition, &arming::conditions(planned))
            .map_err(|error| ExecutorError::Arming(Box::new(error)))?;
        if armings.is_empty() {
            continue;
        }
        let record = execution::uuid(uid)?;
        let scope = scope::live_of(tx, execution_id, record)
            .await?
            .ok_or(ExecutionError::Inconsistent)?
            .id;
        for armed in &armings {
            arm(
                tx,
                &NewWatch {
                    execution_id,
                    scope,
                    key_id: key.key_id(),
                    archetype_id: &armed.archetype_id,
                    template_id: armed.template_id.as_deref(),
                    variable: &armed.variable,
                },
            )
            .await?;
        }
    }
    Ok(())
}

/// Arms the timers and the watches of the records a reach created, each in
/// its record's scope, in the transaction that created them ("Timing and
/// events", Arming; "Data requirements and change detection").
///
/// # Errors
///
/// As [`crate::executor::arm_timers`] and [`arm_reached`].
pub(crate) async fn arm_reach(
    tx: &mut PgConnection,
    execution_id: Uuid,
    definition: &WorkPlan,
    armed: &[RecordTimers],
    items: &[ItemExecution],
    key: Option<&SubjectKey>,
) -> Result<(), ExecutorError> {
    crate::executor::arm_timers(tx, execution_id, armed).await?;
    Box::pin(arm_reached(tx, execution_id, definition, items, key)).await
}
