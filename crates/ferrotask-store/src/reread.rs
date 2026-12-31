// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A watched variable read again (PROC 2.0.0 draft, "Data requirements and
//! change detection").
//!
//! [`reread`] takes one variable [`watch::due`] lists, reads it through its
//! populating call against the EHR its watches are keyed by, and for each
//! of its requirements with a `currency` runs the requirement's stored
//! query to find the newest matching entry and the instant it becomes
//! stale ([`ferrotask_engine::change::watch::stale_at`]). It then writes,
//! in one transaction, the value with its `RECORD_EVENT`, re-evaluates
//! each deferred `until_condition` that reads the variable
//! ([`crate::timing::notify::reevaluate`]), removes the re-reads the read answered
//! and marks each watch's `stale_at`. A read
//! that fails writes nothing, so its re-reads stay pending and the next
//! pass tries again. No specification governs the transaction boundaries:
//! our own design.

use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::change::watch::{WatchSpec, newest, stale_at};
use ferrotask_engine::retrieve::versions::{self, VersionsError};
use ferrotask_engine::system_call::SystemCaller;
use ferrotask_engine::temporal::OutOfRange;
use jiff::{Timestamp, ZonedDateTime};
use openehr_proc::draft::proc_2_0::definition::external_variable::ExternalVariable;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::execution::{self, ExecutionError};
use crate::executor::ExecutorError;
use crate::populate::{self, PopulateError, Populating, Stored};
use crate::transition::Recording;
use crate::unit::Unit;
use crate::watch::{self, Due, WatchError};

/// One due variable to read again.
#[derive(Debug, Clone, Copy)]
pub struct Rereading<'a> {
    /// The work plan execution.
    pub execution_id: Uuid,
    /// The variable as [`watch::due`] lists it.
    pub due: &'a Due,
    /// The variable, as the definition states it.
    pub variable: &'a ExternalVariable,
    /// Its watched requirements, checked at load.
    pub spec: &'a WatchSpec,
    /// The instant of the read, from the clock port.
    pub now: &'a ZonedDateTime,
}

/// A re-read that wrote nothing; its pending re-reads stay.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RereadError<Q, S>
where
    Q: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    /// The variable was not read.
    #[error("the variable was not read")]
    Populate(#[source] PopulateError<Q, S>),
    /// The scope the watches are armed in could not be read.
    #[error("the watches' scope could not be read")]
    Scope(#[source] ExecutionError),
    /// A requirement's stored query or a read of the versions it names was
    /// refused or failed, or no paged read finishes it.
    #[error("a requirement was not read in full")]
    Requirement(#[source] VersionsError<Q>),
    /// A composition does not serialise to its canonical JSON.
    #[error("a composition does not serialise to its canonical JSON")]
    Unread(#[source] serde_json::Error),
    /// The instant an entry becomes stale leaves the range of a date-time.
    #[error("the instant an entry becomes stale is out of range")]
    StaleAt(#[source] OutOfRange),
    /// A watch could not be settled or marked.
    #[error("a watch was not settled")]
    Watch(#[source] WatchError),
    /// A condition the variable's new value re-evaluates could not be
    /// applied.
    #[error("a condition the new value re-evaluates was not applied")]
    Reevaluate(#[source] Box<ExecutorError>),
    /// A statement failed.
    #[error("a re-read statement failed")]
    Store(#[from] sqlx::Error),
}

/// Reads the variable `rereading` names again through its populating call
/// on `cdr` or `systems`, and stores it with its event, settles its
/// re-reads and marks when each watch's newest entry becomes stale.
///
/// A watch whose newest entry is already stale at `now` is marked with no
/// instant: the read took the newest entry there is, and a later commit is
/// a change its watch sees.
///
/// # Errors
///
/// Returns the [`RereadError`] of a read that wrote nothing, a refused or
/// failed call or requirement query included.
pub async fn reread<C, S>(
    pool: &PgPool,
    cdr: &C,
    systems: &S,
    rereading: &Rereading<'_>,
    recording: Recording<'_>,
) -> Result<Stored, RereadError<C::Error, S::Error>>
where
    C: CdrPort + Sync,
    S: SystemCaller + Sync,
{
    let scope = {
        let mut conn = pool.acquire().await?;
        value_scope(&mut conn, rereading, recording).await?
    };
    let populating = Populating {
        execution_id: rereading.execution_id,
        variable: rereading.variable,
        scope,
        now: rereading.now,
    };
    let read = populate::prepare(pool, &populating, recording)
        .await
        .map_err(RereadError::Populate)?;
    let populated = populate::call(&read, &populating, cdr, systems)
        .await
        .map_err(RereadError::Populate)?;
    let marks = marks::<C, S::Error>(rereading, &read.ehr, cdr).await?;
    let mut tx = pool.begin().await?;
    let stored = populate::store(&mut tx, rereading.execution_id, populated, recording)
        .await
        .map_err(RereadError::Populate)?;
    crate::timing::notify::reevaluate(
        &mut Unit::new(&mut tx),
        cdr,
        rereading.execution_id,
        Some(&rereading.variable.name),
        rereading.now,
        recording,
    )
    .await
    .map_err(|error| RereadError::Reevaluate(Box::new(error)))?;
    watch::settle(&mut tx, &rereading.due.rereads)
        .await
        .map_err(RereadError::Watch)?;
    for (watch, at) in marks {
        watch::mark(&mut tx, watch, at)
            .await
            .map_err(RereadError::Watch)?;
    }
    tx.commit().await?;
    Ok(stored)
}

/// The instant each due watch's newest entry becomes stale, from its
/// requirement's stored query run against `ehr`.
async fn marks<C, S>(
    rereading: &Rereading<'_>,
    ehr: &ferrotask_engine::cdr::EhrId,
    cdr: &C,
) -> Result<Vec<(crate::scope::WatchId, Option<Timestamp>)>, RereadError<C::Error, S>>
where
    C: CdrPort + Sync,
    S: std::error::Error + 'static,
{
    let zone = rereading.now.time_zone();
    let now = rereading.now.timestamp();
    let mut marks = Vec::new();
    // NOTE: PROC 2.0.0 draft, "Data requirements and change detection": the read of a watch's currency follows the CDS draft's rules on the subject and the version of an entry.
    for requirement in rereading.spec.requirements() {
        if requirement.currency().is_none() {
            continue;
        }
        let request = requirement
            .request(ehr, rereading.now)
            .map_err(RereadError::StaleAt)?;
        let rows = ferrotask_engine::cdr::query_all(cdr, &request)
            .await
            .map_err(|failed| RereadError::Requirement(VersionsError::Query(failed)))?;
        let latest = versions::named(&rows).map_err(RereadError::Requirement)?;
        let found = versions::read(cdr, ehr, latest)
            .await
            .map_err(RereadError::Requirement)?;
        let rows = versions::rows(requirement, &found.held).map_err(RereadError::Unread)?;
        let at = match newest(requirement, &rows, zone) {
            Some(anchor) => stale_at(requirement, &anchor, zone).map_err(RereadError::StaleAt)?,
            None => None,
        };
        let at = at.filter(|at| *at >= now);
        for watch in &rereading.due.watches {
            if watch.archetype_id == requirement.archetype_id()
                && watch.template_id.as_deref() == requirement.template_id()
            {
                marks.push((watch.id, at));
            }
        }
    }
    Ok(marks)
}

/// The item execution the value of a watch in `rereading.due.scope`
/// belongs to: none in an individual's execution, and in a group-subject
/// execution the nearest enclosing item execution with a patient focus
/// (PROC 2.0.0 draft, "Group subjects").
async fn value_scope<Q, S>(
    conn: &mut PgConnection,
    rereading: &Rereading<'_>,
    recording: Recording<'_>,
) -> Result<Option<Uuid>, RereadError<Q, S>>
where
    Q: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    let subject_kind: Option<String> =
        sqlx::query_scalar("SELECT subject_kind FROM work_plan_execution WHERE execution_id = $1")
            .bind(rereading.execution_id)
            .fetch_optional(&mut *conn)
            .await?;
    if subject_kind
        .ok_or(RereadError::Scope(ExecutionError::Unknown))?
        .as_str()
        == "individual"
    {
        return Ok(None);
    }
    let records: Vec<Uuid> = sqlx::query_scalar(
        "WITH RECURSIVE up (scope_id, kind, record_uid, enclosing_scope, depth) AS ( \
           SELECT scope_id, kind, record_uid, enclosing_scope, 0 FROM scope \
             WHERE scope_id = $1 AND execution_id = $2 \
           UNION ALL \
           SELECT s.scope_id, s.kind, s.record_uid, s.enclosing_scope, up.depth + 1 \
             FROM scope s JOIN up ON s.scope_id = up.enclosing_scope) \
         SELECT record_uid FROM up WHERE kind IN ('task_execution', 'group') ORDER BY depth",
    )
    .bind(rereading.due.scope.0)
    .bind(rereading.execution_id)
    .fetch_all(&mut *conn)
    .await?;
    for record in records {
        let item = execution::item(conn, record, recording.keys())
            .await
            .map_err(RereadError::Scope)?;
        let focused = match &item.record {
            ItemExecution::TaskExecution(task) => task.ehr_id.is_some(),
            ItemExecution::GroupExecution(group) => group.ehr_id.is_some(),
        };
        if focused {
            return Ok(Some(record));
        }
    }
    Ok(None)
}
