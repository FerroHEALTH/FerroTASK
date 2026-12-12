// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS Hooks user mapping (`docs/architecture.md` sections 8.1 and
//! 11.3): which CDR subject a trusted CDS client's `context.userId` names.
//!
//! A mapping is a versioned row set under one `mapping_id`. An
//! administrator proposes a mapping or a change of one, and it takes effect
//! only when a second administrator, who is not its proposer, approves it;
//! the store's trigger refuses the proposer's own approval. Retiring a
//! mapping is the safe direction and takes effect at once. Each step is one
//! row written with its signed journal entry in one transaction. The
//! mapping in force for a pair is its newest approved or retired row whose
//! entry no fork record superseded. No specification governs this: our own
//! design.

use serde_json::value::RawValue;
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::journal::{Appended, EntryType, JournalError, JournalSigner, SinkView, append};

/// The state of one row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Proposed by one administrator, not yet in force.
    Proposed,
    /// Approved by a second administrator, in force.
    Approved,
    /// Retired, in force as no mapping.
    Retired,
}

impl State {
    const fn name(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Approved => "approved",
            Self::Retired => "retired",
        }
    }

    fn of(name: &str) -> Result<Self, MappingError> {
        match name {
            "proposed" => Ok(Self::Proposed),
            "approved" => Ok(Self::Approved),
            "retired" => Ok(Self::Retired),
            _ => Err(MappingError::Unread),
        }
    }

    const fn entry(self) -> EntryType {
        match self {
            Self::Proposed => EntryType::UserMappingProposal,
            Self::Approved => EntryType::UserMappingApproval,
            Self::Retired => EntryType::UserMappingRetirement,
        }
    }
}

/// One row of a mapping. Its `Debug` names no user and no subject.
#[derive(Clone, PartialEq, Eq)]
pub struct Row {
    /// The mapping.
    pub mapping_id: Uuid,
    /// The row's version.
    pub version: i32,
    /// The CDS client's `iss`.
    pub client_iss: String,
    /// The hook's `context.userId`.
    pub user_id: String,
    /// The CDR subject it maps to.
    pub cdr_subject: String,
    /// The row's state.
    pub state: State,
    /// The subject of the administrator who wrote it.
    pub set_by: String,
}

impl std::fmt::Debug for Row {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Row")
            .field("mapping_id", &self.mapping_id)
            .field("version", &self.version)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// A mapping step the store refuses or could not take.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MappingError {
    /// No mapping has this id.
    #[error("no user mapping has this id")]
    Unknown,
    /// Another live mapping already names this client and user.
    #[error("another user mapping already names this client and user")]
    Taken,
    /// The mapping's newest row is no proposal to approve.
    #[error("the user mapping has no pending proposal")]
    NoProposal,
    /// The approver proposed the change.
    #[error("the proposer of a user mapping cannot approve it")]
    OwnProposal,
    /// The mapping is retired already.
    #[error("the user mapping is retired")]
    Retired,
    /// A stored row names no state this build reads.
    #[error("a user mapping row names no state this build reads")]
    Unread,
    /// The journal refused the step.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The journal entry could not be written.
    #[error("a user mapping journal entry could not be written")]
    Entry(#[source] serde_json::Error),
    /// A statement failed.
    #[error("a user mapping statement failed")]
    Store(#[from] sqlx::Error),
}

/// A mapping step's journal entry.
#[derive(serde::Serialize)]
struct Entry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    mapping_id: Uuid,
    version: i32,
    client_iss: &'a str,
    user_id: &'a str,
    cdr_subject: &'a str,
    set_by: &'a str,
}

/// A mapping step's journal entry as the replay reads it.
#[derive(serde::Deserialize)]
struct Replayed {
    mapping_id: Uuid,
    version: i32,
    client_iss: String,
    user_id: String,
    cdr_subject: String,
    set_by: String,
}

/// The newest row of each mapping whose entry stands, `pair` narrowing it
/// to one client and user.
const NEWEST: &str = "SELECT DISTINCT ON (mapping_id) mapping_id, version, client_iss, user_id, cdr_subject, state, set_by \
     FROM user_mapping m WHERE NOT journal_entry_superseded(m.journal_entry)";

type Read = (Uuid, i32, String, String, String, String, String);

fn row(read: Read) -> Result<Row, MappingError> {
    let (mapping_id, version, client_iss, user_id, cdr_subject, state, set_by) = read;
    Ok(Row {
        mapping_id,
        version,
        client_iss,
        user_id,
        cdr_subject,
        state: State::of(&state)?,
        set_by,
    })
}

/// Returns the newest row of every mapping, by mapping id.
///
/// # Errors
///
/// Returns [`MappingError::Store`] when the read fails and
/// [`MappingError::Unread`] for a row of an unknown state.
pub async fn list(connection: &mut PgConnection) -> Result<Vec<Row>, MappingError> {
    let rows: Vec<Read> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{NEWEST} ORDER BY mapping_id, version DESC"
    )))
    .fetch_all(&mut *connection)
    .await?;
    rows.into_iter().map(row).collect()
}

/// Returns the CDR subject in force for the client `client_iss` and the
/// user `user_id`, or `None` when no approved mapping names them.
///
/// # Errors
///
/// Returns [`MappingError::Store`] when the read fails.
pub async fn subject(
    connection: &mut PgConnection,
    client_iss: &str,
    user_id: &str,
) -> Result<Option<String>, MappingError> {
    let subject: Option<String> = sqlx::query_scalar(
        "SELECT cdr_subject FROM (\
           SELECT DISTINCT ON (mapping_id) cdr_subject, state FROM user_mapping m \
           WHERE client_iss = $1 AND user_id = $2 AND state <> 'proposed' \
             AND NOT journal_entry_superseded(m.journal_entry) \
           ORDER BY mapping_id, version DESC) newest \
         WHERE state = 'approved' LIMIT 1",
    )
    .bind(client_iss)
    .bind(user_id)
    .fetch_optional(&mut *connection)
    .await?;
    Ok(subject)
}

/// Returns the newest row of `mapping_id`, locking the mapping's rows.
async fn newest(tx: &mut PgConnection, mapping_id: Uuid) -> Result<Option<Row>, MappingError> {
    // NOTE: no specification governs this: our own design; the advisory lock orders two steps on one mapping.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 7154))")
        .bind(mapping_id)
        .execute(&mut *tx)
        .await?;
    let read: Option<Read> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{NEWEST} AND mapping_id = $1 ORDER BY mapping_id, version DESC"
    )))
    .bind(mapping_id)
    .fetch_optional(&mut *tx)
    .await?;
    read.map(row).transpose()
}

/// Writes `row` with its journal entry inside `tx`.
async fn write(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    row: &Row,
) -> Result<Appended, MappingError> {
    let entry = serde_json::to_string(&Entry {
        kind: row.state.entry().name(),
        mapping_id: row.mapping_id,
        version: row.version,
        client_iss: &row.client_iss,
        user_id: &row.user_id,
        cdr_subject: &row.cdr_subject,
        set_by: &row.set_by,
    })
    .and_then(RawValue::from_string)
    .map_err(MappingError::Entry)?;
    let appended = append(tx, signer, &entry, view).await?;
    sqlx::query(
        "INSERT INTO user_mapping (mapping_id, version, client_iss, user_id, cdr_subject, state, set_by, journal_entry) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(row.mapping_id)
    .bind(row.version)
    .bind(&row.client_iss)
    .bind(&row.user_id)
    .bind(&row.cdr_subject)
    .bind(row.state.name())
    .bind(&row.set_by)
    .bind(appended.entry_hash.as_slice())
    .execute(&mut **tx)
    .await?;
    Ok(appended)
}

/// What a proposal names.
#[derive(Debug, Clone, Copy)]
pub struct Proposal<'a> {
    /// The mapping a change proposes for, or `None` for a new mapping.
    pub mapping_id: Option<Uuid>,
    /// The CDS client's `iss`.
    pub client_iss: &'a str,
    /// The hook's `context.userId`.
    pub user_id: &'a str,
    /// The CDR subject.
    pub cdr_subject: &'a str,
    /// The subject of the proposing administrator.
    pub set_by: &'a str,
}

/// Proposes `proposal` inside `tx` and returns its row.
///
/// # Errors
///
/// Returns [`MappingError::Unknown`] for a change of no mapping,
/// [`MappingError::Retired`] for a change of a retired one,
/// [`MappingError::Taken`] when another live mapping names the pair, and
/// [`MappingError::Journal`] or [`MappingError::Store`] when the step is
/// not written.
pub async fn propose(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    proposal: Proposal<'_>,
) -> Result<Row, MappingError> {
    // NOTE: no specification governs this: our own design; one lock per pair keeps two live mappings of it apart.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1 || ' ' || $2, 7155))")
        .bind(proposal.client_iss)
        .bind(proposal.user_id)
        .execute(&mut **tx)
        .await?;
    let (mapping_id, version) = match proposal.mapping_id {
        None => (
            sqlx::query_scalar("SELECT gen_random_uuid()")
                .fetch_one(&mut **tx)
                .await?,
            1,
        ),
        Some(id) => match newest(tx, id).await? {
            None => return Err(MappingError::Unknown),
            Some(row) if row.state == State::Retired => return Err(MappingError::Retired),
            Some(row) => (id, row.version + 1),
        },
    };
    let others: Vec<Read> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{NEWEST} AND client_iss = $1 AND user_id = $2 AND mapping_id <> $3 ORDER BY mapping_id, version DESC"
    )))
    .bind(proposal.client_iss)
    .bind(proposal.user_id)
    .bind(mapping_id)
    .fetch_all(&mut **tx)
    .await?;
    for other in others {
        if row(other)?.state != State::Retired {
            return Err(MappingError::Taken);
        }
    }
    let proposed = Row {
        mapping_id,
        version,
        client_iss: proposal.client_iss.to_owned(),
        user_id: proposal.user_id.to_owned(),
        cdr_subject: proposal.cdr_subject.to_owned(),
        state: State::Proposed,
        set_by: proposal.set_by.to_owned(),
    };
    write(tx, signer, view, &proposed).await?;
    Ok(proposed)
}

/// Approves the pending proposal of `mapping_id` for `set_by` inside `tx`
/// and returns the row now in force.
///
/// # Errors
///
/// Returns [`MappingError::Unknown`] for no such mapping,
/// [`MappingError::NoProposal`] when its newest row is no proposal,
/// [`MappingError::OwnProposal`] for the proposer, and
/// [`MappingError::Journal`] or [`MappingError::Store`] when the step is
/// not written.
pub async fn approve(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    mapping_id: Uuid,
    set_by: &str,
) -> Result<Row, MappingError> {
    let proposed = newest(tx, mapping_id).await?.ok_or(MappingError::Unknown)?;
    if proposed.state != State::Proposed {
        return Err(MappingError::NoProposal);
    }
    if proposed.set_by == set_by {
        return Err(MappingError::OwnProposal);
    }
    let approved = Row {
        version: proposed.version + 1,
        state: State::Approved,
        set_by: set_by.to_owned(),
        ..proposed
    };
    write(tx, signer, view, &approved).await?;
    Ok(approved)
}

/// Retires `mapping_id` for `set_by` inside `tx`, at once, and returns the
/// retired row; a pending proposal is retired with it.
///
/// # Errors
///
/// Returns [`MappingError::Unknown`] for no such mapping,
/// [`MappingError::Retired`] for one retired already, and
/// [`MappingError::Journal`] or [`MappingError::Store`] when the step is
/// not written.
pub async fn retire(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    mapping_id: Uuid,
    set_by: &str,
) -> Result<Row, MappingError> {
    let current = newest(tx, mapping_id).await?.ok_or(MappingError::Unknown)?;
    if current.state == State::Retired {
        return Err(MappingError::Retired);
    }
    let retired = Row {
        version: current.version + 1,
        state: State::Retired,
        set_by: set_by.to_owned(),
        ..current
    };
    write(tx, signer, view, &retired).await?;
    Ok(retired)
}

/// Applies a verified mapping step of `kind` again inside `tx` under its
/// journal entry `entry_hash`, for the journal replay (section 8.5), and
/// returns whether it changed anything.
///
/// The row is written as the entry states it. A step whose row the store
/// holds already, or one that does not follow the mapping's newest row
/// the restored store holds, is recorded and changes nothing; the store's
/// trigger still refuses an approval by its own proposer.
///
/// # Errors
///
/// Returns [`MappingError::Entry`] for an entry that does not read,
/// [`MappingError::Unread`] for a type that is no mapping step, and
/// [`MappingError::Store`] when a statement fails.
pub async fn replay(
    tx: &mut PgConnection,
    kind: EntryType,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, MappingError> {
    let state = match kind {
        EntryType::UserMappingProposal => State::Proposed,
        EntryType::UserMappingApproval => State::Approved,
        EntryType::UserMappingRetirement => State::Retired,
        _ => return Err(MappingError::Unread),
    };
    let read: Replayed = serde_json::from_str(entry.get()).map_err(MappingError::Entry)?;
    let newest = newest(tx, read.mapping_id).await?;
    let follows = match &newest {
        None => read.version == 1 && state == State::Proposed,
        Some(row) => row.version.checked_add(1) == Some(read.version),
    };
    if !follows {
        return Ok(false);
    }
    let written = sqlx::query(
        "INSERT INTO user_mapping (mapping_id, version, client_iss, user_id, cdr_subject, state, set_by, journal_entry) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT DO NOTHING",
    )
    .bind(read.mapping_id)
    .bind(read.version)
    .bind(&read.client_iss)
    .bind(&read.user_id)
    .bind(&read.cdr_subject)
    .bind(state.name())
    .bind(&read.set_by)
    .bind(entry_hash.as_slice())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    Ok(written > 0)
}
