// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `PROPOSAL` and `HOLD` records of the PROC 2.0.0 draft
//! (`docs/architecture.md` section 7.3).
//!
//! Each write runs inside the caller's transaction, so the executor puts a
//! proposal's confirmation or a hold's end, the task move it applies and
//! their history events in one commit. A new record and each step of it
//! append the caller's events, the engine's `RECORD_EVENT`s, to the work
//! plan execution's history in the order given. A target has at most one pending
//! proposal per move ([`MoveError::Duplicate`]); a decision or an end
//! writes under the row version it read ([`MoveError::Conflict`]), and the
//! schema refuses a second one. No specification governs the store: our
//! own design.

use ferrotask_engine::history::Pending;
use jiff::Timestamp;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::Stored;
use crate::halt::{self, HaltError};
use crate::history::{self, EventTarget, Head, HistoryError};
use crate::timer::ClaimInstant;
use crate::transition::Recording;

/// A proposal or hold write or read that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MoveError {
    /// The record does not exist.
    #[error("the record does not exist")]
    NotFound,
    /// A pending proposal for the same move of the target, or an open hold
    /// on the task, exists.
    #[error("a pending proposal for the same move, or an open hold on the task, exists")]
    Duplicate(#[source] sqlx::Error),
    /// The row version is not the one the write expected.
    #[error("the record changed under the write")]
    Conflict {
        /// The row version the write expected.
        expected: i64,
    },
    /// The record's state is outside its set, or it has no events to record.
    #[error("the record cannot be stored as given")]
    Invalid,
    /// A `hold_until` is no RFC 3339 instant.
    #[error("the hold's hold_until is no instant")]
    Instant(#[source] jiff::Error),
    /// The record cannot be encoded or a stored one decoded.
    #[error("the record's JSON is not readable")]
    Json(#[source] serde_json::Error),
    /// A history append failed.
    #[error("the record's history was not written")]
    History(#[source] HistoryError),
    /// The halts in force could not be read.
    #[error("the halts in force could not be read")]
    Halts(#[source] HaltError),
    /// A statement failed.
    #[error("a proposal or hold statement failed")]
    Store(#[source] sqlx::Error),
}

fn store_error(error: sqlx::Error) -> MoveError {
    match &error {
        sqlx::Error::Database(database) if database.is_unique_violation() => {
            MoveError::Duplicate(error)
        }
        _ => MoveError::Store(error),
    }
}

/// Returns the key of the move a proposal stands for: its kind, verb and
/// branch.
#[must_use]
pub fn move_key(proposal: &Proposal) -> String {
    format!(
        "{}:{}:{}",
        proposal.kind.as_str(),
        proposal
            .transition
            .as_ref()
            .map_or("", |verb| verb.as_str()),
        proposal.branch_id.as_deref().unwrap_or_default(),
    )
}

async fn append(
    tx: &mut PgConnection,
    execution_id: Uuid,
    recording: Recording<'_>,
    events: Vec<Pending>,
) -> Result<Head, MoveError> {
    let target = EventTarget {
        instance_id: execution_id,
        data_category: history::Category::Execution,
        subject: recording.subject,
    };
    let mut head = None;
    for pending in events {
        head = Some(
            history::append_event(tx, target, |seq| pending.at(seq))
                .await
                .map_err(MoveError::History)?
                .0,
        );
    }
    head.ok_or(MoveError::Invalid)
}

/// Stores a new pending `proposal` of `execution_id` with its `events`.
///
/// # Errors
///
/// Returns [`MoveError::Duplicate`] when a proposal for the same move of the
/// target is pending, [`MoveError::Invalid`] for a proposal not pending or
/// no events, and another [`MoveError`] when a write fails.
pub async fn propose(
    tx: &mut PgConnection,
    execution_id: Uuid,
    proposal: &Proposal,
    recording: Recording<'_>,
    events: Vec<Pending>,
) -> Result<Head, MoveError> {
    if proposal.state.as_str() != "pending" {
        return Err(MoveError::Invalid);
    }
    sqlx::query(
        "INSERT INTO proposal (proposal_id, execution_id, target, move, proposal_state, record) \
         VALUES ($1, $2, $3, $4, $5, $6::jsonb)",
    )
    .bind(proposal.uid.value())
    .bind(execution_id)
    .bind(proposal.target.value())
    .bind(move_key(proposal))
    .bind(proposal.state.as_str())
    .bind(serde_json::to_string(proposal).map_err(MoveError::Json)?)
    .execute(&mut *tx)
    .await
    .map_err(store_error)?;
    append(tx, execution_id, recording, events).await
}

/// Writes the decided or withdrawn `proposal` over the row at version
/// `expected`, with its `events`.
///
/// # Errors
///
/// Returns [`MoveError::NotFound`] for no such proposal,
/// [`MoveError::Conflict`] when the row is not at `expected` or no longer
/// pending, and another [`MoveError`] when a write fails.
pub async fn decide(
    tx: &mut PgConnection,
    proposal: &Proposal,
    expected: i64,
    recording: Recording<'_>,
    events: Vec<Pending>,
) -> Result<Head, MoveError> {
    let next = expected
        .checked_add(1)
        .ok_or(MoveError::Conflict { expected })?;
    let execution_id: Option<Uuid> = sqlx::query_scalar(
        "UPDATE proposal SET proposal_state = $1, record = $2::jsonb, row_version = $3 \
         WHERE proposal_id = $4 AND row_version = $5 AND proposal_state = 'pending' \
         RETURNING execution_id",
    )
    .bind(proposal.state.as_str())
    .bind(serde_json::to_string(proposal).map_err(MoveError::Json)?)
    .bind(next)
    .bind(proposal.uid.value())
    .bind(expected)
    .fetch_optional(&mut *tx)
    .await
    .map_err(store_error)?;
    let Some(execution_id) = execution_id else {
        return Err(missing_or_conflict(tx, "proposal", proposal.uid.value(), expected).await);
    };
    append(tx, execution_id, recording, events).await
}

/// Reads the proposal `proposal_id`.
///
/// # Errors
///
/// Returns [`MoveError::Store`] when the read fails and [`MoveError::Json`]
/// when the stored record does not decode.
pub async fn proposal(
    tx: &mut PgConnection,
    proposal_id: &str,
) -> Result<Option<Stored<Proposal>>, MoveError> {
    read(tx, "proposal", proposal_id).await
}

/// Reads the pending proposals of `target` in `execution_id`, oldest first.
///
/// # Errors
///
/// Returns [`MoveError::Store`] when the read fails and [`MoveError::Json`]
/// when a stored record does not decode.
pub async fn pending(
    tx: &mut PgConnection,
    execution_id: Uuid,
    target: &str,
) -> Result<Vec<Stored<Proposal>>, MoveError> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT record::text, row_version FROM proposal \
         WHERE execution_id = $1 AND target = $2 AND proposal_state = 'pending' \
         ORDER BY record ->> 'created_time', proposal_id",
    )
    .bind(execution_id)
    .bind(target)
    .fetch_all(&mut *tx)
    .await
    .map_err(MoveError::Store)?;
    decoded(execution_id, rows)
}

fn hold_until(hold: &Hold) -> Result<Option<i64>, MoveError> {
    hold.hold_until
        .as_deref()
        .map(|until| {
            until
                .value
                .parse::<Timestamp>()
                .map(Timestamp::as_microsecond)
                .map_err(MoveError::Instant)
        })
        .transpose()
}

/// Inserts the open `hold` of `execution_id` whose events the caller
/// appends.
///
/// # Errors
///
/// Returns [`MoveError::Duplicate`] when the task has an open hold,
/// [`MoveError::Invalid`] for a hold not open, [`MoveError::Instant`] for a
/// `hold_until` that is no instant, and another [`MoveError`] when the
/// insert fails.
pub(crate) async fn insert_hold(
    tx: &mut PgConnection,
    execution_id: Uuid,
    hold: &Hold,
) -> Result<(), MoveError> {
    if hold.state.as_str() != "open" {
        return Err(MoveError::Invalid);
    }
    sqlx::query(
        "INSERT INTO hold (hold_id, execution_id, task_execution, hold_state, hold_until, record) \
         VALUES ($1, $2, $3, $4, timestamptz 'epoch' + $5 * interval '1 microsecond', $6::jsonb)",
    )
    .bind(hold.uid.value())
    .bind(execution_id)
    .bind(hold.task_execution.value())
    .bind(hold.state.as_str())
    .bind(hold_until(hold)?)
    .bind(serde_json::to_string(hold).map_err(MoveError::Json)?)
    .execute(&mut *tx)
    .await
    .map_err(store_error)?;
    Ok(())
}

/// Stores a new open `hold` of `execution_id` with its `events`.
///
/// # Errors
///
/// Returns [`MoveError::Duplicate`] when the task has an open hold,
/// [`MoveError::Invalid`] for a hold not open or no events,
/// [`MoveError::Instant`] for a `hold_until` that is no instant, and another
/// [`MoveError`] when a write fails.
pub async fn open_hold(
    tx: &mut PgConnection,
    execution_id: Uuid,
    hold: &Hold,
    recording: Recording<'_>,
    events: Vec<Pending>,
) -> Result<Head, MoveError> {
    insert_hold(tx, execution_id, hold).await?;
    append(tx, execution_id, recording, events).await
}

/// Writes the ended `hold` over the row at version `expected`, with its
/// `events`.
///
/// # Errors
///
/// Returns [`MoveError::NotFound`] for no such hold, [`MoveError::Conflict`]
/// when the row is not at `expected` or no longer open, and another
/// [`MoveError`] when a write fails.
pub async fn end_hold(
    tx: &mut PgConnection,
    hold: &Hold,
    expected: i64,
    recording: Recording<'_>,
    events: Vec<Pending>,
) -> Result<Head, MoveError> {
    let next = expected
        .checked_add(1)
        .ok_or(MoveError::Conflict { expected })?;
    let execution_id: Option<Uuid> = sqlx::query_scalar(
        "UPDATE hold SET hold_state = $1, record = $2::jsonb, row_version = $3 \
         WHERE hold_id = $4 AND row_version = $5 AND hold_state = 'open' \
         RETURNING execution_id",
    )
    .bind(hold.state.as_str())
    .bind(serde_json::to_string(hold).map_err(MoveError::Json)?)
    .bind(next)
    .bind(hold.uid.value())
    .bind(expected)
    .fetch_optional(&mut *tx)
    .await
    .map_err(store_error)?;
    let Some(execution_id) = execution_id else {
        return Err(missing_or_conflict(tx, "hold", hold.uid.value(), expected).await);
    };
    append(tx, execution_id, recording, events).await
}

/// Reads the hold `hold_id`.
///
/// # Errors
///
/// Returns [`MoveError::Store`] when the read fails and [`MoveError::Json`]
/// when the stored record does not decode.
pub async fn hold(tx: &mut PgConnection, hold_id: &str) -> Result<Option<Stored<Hold>>, MoveError> {
    read(tx, "hold", hold_id).await
}

/// Reads up to `limit` open holds whose `hold_until` has passed at `at`,
/// earliest first, locking each and skipping one another replica holds.
///
/// A hold is held, and not read, while the store is in safe mode or the
/// global halt is set, while a halt of its execution's artefact is set, and
/// while its execution is suspended, as a timer is (`timer::claim_due`).
///
/// # Errors
///
/// Returns [`MoveError::Halts`] when the halts cannot be read,
/// [`MoveError::Store`] when the read fails and [`MoveError::Json`] when a
/// stored record does not decode.
pub async fn due_holds(
    tx: &mut PgConnection,
    at: ClaimInstant,
    limit: i64,
) -> Result<Vec<Stored<Hold>>, MoveError> {
    let halts = halt::in_force(&mut *tx).await.map_err(MoveError::Halts)?;
    if halts.all() {
        return Ok(Vec::new());
    }
    let halted: Vec<Vec<u8>> = halts.artefacts.iter().map(|hash| hash.to_vec()).collect();
    let rows: Vec<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT h.execution_id, h.record::text, h.row_version FROM hold h \
         WHERE h.hold_state = 'open' \
           AND h.hold_until <= coalesce(timestamptz 'epoch' + $1 * interval '1 microsecond', clock_timestamp()) \
           AND NOT EXISTS ( \
             SELECT 1 FROM work_plan_execution p \
             WHERE p.execution_id = h.execution_id \
               AND (p.artefact_hash = ANY($2) OR p.status = 'suspended')) \
         ORDER BY h.hold_until, h.hold_id LIMIT $3 FOR UPDATE OF h SKIP LOCKED",
    )
    .bind(at.micros())
    .bind(halted)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await
    .map_err(MoveError::Store)?;
    rows.into_iter()
        .map(|(execution_id, record, row_version)| {
            Ok(Stored {
                execution_id,
                record: serde_json::from_str(&record).map_err(MoveError::Json)?,
                row_version,
            })
        })
        .collect()
}

/// A record kept in a table of its own: a `PROPOSAL` or a `HOLD`.
pub trait MoveRecord: serde::de::DeserializeOwned {
    /// The table that keeps it.
    const TABLE: &'static str;
}

impl MoveRecord for Proposal {
    const TABLE: &'static str = "proposal";
}

impl MoveRecord for Hold {
    const TABLE: &'static str = "hold";
}

/// Reads the proposals or holds of `execution_id` in every state, in
/// creation order, in one query.
///
/// # Errors
///
/// Returns [`MoveError::Store`] when the read fails and [`MoveError::Json`]
/// when a stored record does not decode.
pub async fn of_execution<T: MoveRecord>(
    tx: &mut PgConnection,
    execution_id: Uuid,
) -> Result<Vec<Stored<T>>, MoveError> {
    let table = T::TABLE;
    let rows: Vec<(String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT record::text, row_version FROM {table} WHERE execution_id = $1 \
         ORDER BY record ->> 'created_time', {table}_id"
    )))
    .bind(execution_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(MoveError::Store)?;
    decoded(execution_id, rows)
}

async fn read<T: serde::de::DeserializeOwned>(
    tx: &mut PgConnection,
    table: &'static str,
    id: &str,
) -> Result<Option<Stored<T>>, MoveError> {
    let row: Option<(Uuid, String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT execution_id, record::text, row_version FROM {table} WHERE {table}_id = $1"
    )))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(MoveError::Store)?;
    row.map(|(execution_id, record, row_version)| {
        Ok(Stored {
            execution_id,
            record: serde_json::from_str(&record).map_err(MoveError::Json)?,
            row_version,
        })
    })
    .transpose()
}

async fn missing_or_conflict(
    tx: &mut PgConnection,
    table: &'static str,
    id: &str,
    expected: i64,
) -> MoveError {
    let found: Result<Option<i64>, sqlx::Error> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT 1::bigint FROM {table} WHERE {table}_id = $1"
    )))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await;
    match found {
        Ok(None) => MoveError::NotFound,
        Ok(Some(_)) => MoveError::Conflict { expected },
        Err(error) => MoveError::Store(error),
    }
}

/// The stored records of `execution_id` from their JSON text and row
/// version.
fn decoded<T: serde::de::DeserializeOwned>(
    execution_id: Uuid,
    rows: Vec<(String, i64)>,
) -> Result<Vec<Stored<T>>, MoveError> {
    rows.into_iter()
        .map(|(record, row_version)| {
            Ok(Stored {
                execution_id,
                record: serde_json::from_str(&record).map_err(MoveError::Json)?,
                row_version,
            })
        })
        .collect()
}
