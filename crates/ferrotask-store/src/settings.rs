// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `setting` table (`docs/architecture.md` sections 8.1 and 25.11).
//!
//! Rows are append only: a proposal, an approval, a refusal and a
//! withdrawal are each a row, written with its journal entry in one
//! transaction, and a committed change notifies [`CHANNEL`] so every
//! replica reloads. The current value of a group is its latest approved
//! row. The value is JSON the server's typed schema reads; the store keeps
//! it as it was written. No specification governs this: our own design.

use serde_json::value::RawValue;
use sqlx::{AssertSqlSafe, PgConnection, PgPool, Postgres, Transaction};

use crate::journal::{Appended, EntryType, JournalError, JournalSigner, SinkView, append};
use crate::page::Window;

/// The channel a committed settings change notifies.
pub const CHANNEL: &str = "ferrotask_settings";

/// The state of a settings row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Waiting for its approver.
    Proposed,
    /// The group's value from this row on.
    Approved,
    /// Refused by an approver.
    Refused,
    /// Withdrawn by its proposer.
    Withdrawn,
}

impl State {
    /// Returns the state as the table names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Approved => "approved",
            Self::Refused => "refused",
            Self::Withdrawn => "withdrawn",
        }
    }

    fn named(name: &str) -> Option<Self> {
        [
            Self::Proposed,
            Self::Approved,
            Self::Refused,
            Self::Withdrawn,
        ]
        .into_iter()
        .find(|state| state.name() == name)
    }
}

/// One stored settings row. `Debug` names no person.
#[derive(Clone, PartialEq, Eq)]
pub struct Row {
    /// The row id, the settings version an approved row starts.
    pub id: i64,
    /// The group's name.
    pub group: String,
    /// The schema version the value was written in.
    pub schema_version: i32,
    /// The value, as JSON.
    pub value: String,
    /// The state.
    pub state: State,
    /// The approved row the value replaces.
    pub replaces: Option<i64>,
    /// The proposal this row decides.
    pub proposal: Option<i64>,
    /// The proposer's subject.
    pub proposer: String,
    /// The approver's subject.
    pub approver: Option<String>,
    /// The subject of the person who refused the proposal.
    pub refuser: Option<String>,
    /// The journal sequence of the row's entry.
    pub journal_seq: i64,
}

impl std::fmt::Debug for Row {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Row")
            .field("id", &self.id)
            .field("group", &self.group)
            .field("schema_version", &self.schema_version)
            .field("state", &self.state)
            .field("replaces", &self.replaces)
            .field("proposal", &self.proposal)
            .field("journal_seq", &self.journal_seq)
            .finish_non_exhaustive()
    }
}

/// A row to write.
#[derive(Debug, Clone, Copy)]
pub struct NewRow<'a> {
    /// The group's name.
    pub group: &'a str,
    /// The schema version of the value.
    pub schema_version: i32,
    /// The value, as JSON.
    pub value: &'a RawValue,
    /// The state.
    pub state: State,
    /// The approved row the value replaces.
    pub replaces: Option<i64>,
    /// The proposal this row decides.
    pub proposal: Option<i64>,
    /// The proposer's subject.
    pub proposer: &'a str,
    /// The approver's subject.
    pub approver: Option<&'a str>,
    /// The subject of the person who refused the proposal.
    pub refuser: Option<&'a str>,
}

/// A settings read or write that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SettingsError {
    /// A statement failed.
    #[error("a settings statement failed")]
    Store(#[from] sqlx::Error),
    /// The journal write failed, which refuses the change.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// A row carries a state this build does not know.
    #[error("a settings row carries an unknown state")]
    UnknownState,
    /// A replayed journal entry does not read as a settings change.
    #[error("a replayed journal entry does not read as a settings change")]
    Entry(#[source] serde_json::Error),
    /// The replayed entry is no settings change.
    #[error("the replayed journal entry is no settings change")]
    NotSettings,
}

const COLUMNS: &str = "id, setting_group, schema_version, value::text, state, replaces, proposal, \
                       proposer, approver, refuser, journal_seq";

/// The condition that holds a row to one whose journal entry no fork
/// record superseded (section 8.5).
const LIVE: &str = "NOT journal_entry_superseded(setting.journal_entry)";

type RawRow = (
    i64,
    String,
    i32,
    String,
    String,
    Option<i64>,
    Option<i64>,
    String,
    Option<String>,
    Option<String>,
    i64,
);

fn row(raw: RawRow) -> Result<Row, SettingsError> {
    let (
        id,
        group,
        schema_version,
        value,
        state,
        replaces,
        proposal,
        proposer,
        approver,
        refuser,
        journal_seq,
    ) = raw;
    Ok(Row {
        id,
        group,
        schema_version,
        value,
        state: State::named(&state).ok_or(SettingsError::UnknownState)?,
        replaces,
        proposal,
        proposer,
        approver,
        refuser,
        journal_seq,
    })
}

/// Returns each group's current row, the latest approved one, by group
/// name, as many as `window` selects.
///
/// # Errors
///
/// Returns [`SettingsError`] when the read fails.
pub async fn current(pool: &PgPool, window: Window) -> Result<Vec<Row>, SettingsError> {
    let raw: Vec<RawRow> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT DISTINCT ON (setting_group) {COLUMNS} FROM setting \
         WHERE state = 'approved' AND {LIVE} ORDER BY setting_group, id DESC \
         OFFSET $1 LIMIT $2"
    )))
    .bind(window.offset())
    .bind(window.limit())
    .fetch_all(pool)
    .await?;
    raw.into_iter().map(row).collect()
}

/// Returns the proposals no later row decided that `window` selects,
/// oldest first.
///
/// # Errors
///
/// Returns [`SettingsError`] when the read fails.
pub async fn pending(pool: &PgPool, window: Window) -> Result<Vec<Row>, SettingsError> {
    let raw: Vec<RawRow> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM setting WHERE state = 'proposed' AND {LIVE} \
         AND NOT EXISTS (SELECT 1 FROM setting decided WHERE decided.proposal = setting.id \
         AND NOT journal_entry_superseded(decided.journal_entry)) ORDER BY id \
         OFFSET $1 LIMIT $2"
    )))
    .bind(window.offset())
    .bind(window.limit())
    .fetch_all(pool)
    .await?;
    raw.into_iter().map(row).collect()
}

/// Returns the current row of `group` read inside `tx`, so an acting
/// transaction sees the committed value and no snapshot.
///
/// # Errors
///
/// Returns [`SettingsError`] when the read fails.
pub async fn current_in(tx: &mut PgConnection, group: &str) -> Result<Option<Row>, SettingsError> {
    let raw: Option<RawRow> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM setting WHERE setting_group = $1 AND state = 'approved' \
         AND {LIVE} ORDER BY id DESC LIMIT 1"
    )))
    .bind(group)
    .fetch_optional(&mut *tx)
    .await?;
    raw.map(row).transpose()
}

/// Returns the row `id`, with whether a later row decided it.
///
/// # Errors
///
/// Returns [`SettingsError`] when the read fails.
pub async fn proposal_in(
    tx: &mut PgConnection,
    id: i64,
) -> Result<Option<(Row, bool)>, SettingsError> {
    let raw: Option<RawRow> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM setting WHERE id = $1 AND {LIVE}"
    )))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(found) = raw.map(row).transpose()? else {
        return Ok(None);
    };
    let decided: bool = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT 1 FROM setting WHERE proposal = $1 AND {LIVE})"
    )))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    Ok(Some((found, decided)))
}

/// Takes the settings write lock of `tx`, so two writes of one group never
/// both read the same current row.
///
/// # Errors
///
/// Returns [`SettingsError`] when the lock fails.
pub async fn lock(tx: &mut Transaction<'_, Postgres>) -> Result<(), SettingsError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(WRITE_LOCK)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// The advisory lock every settings write takes.
const WRITE_LOCK: i64 = 0x4654_5345_5454_4e01;

/// Writes `new` with the journal entry `entry` in `tx`, checked against
/// `view`, and notifies [`CHANNEL`] on commit; returns the row id and its
/// journal entry.
///
/// # Errors
///
/// Returns [`SettingsError`] when the journal write or the insert fails;
/// the caller's transaction then fails and nothing is stored.
pub async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    new: NewRow<'_>,
    entry: &RawValue,
    signer: &dyn JournalSigner,
    view: SinkView,
) -> Result<(i64, Appended), SettingsError> {
    let appended = append(tx, signer, entry, view).await?;
    let id = insert_under(tx, new, appended).await?;
    Ok((id, appended))
}

/// Writes `new` under the journal entry `appended` already written in `tx`,
/// for a change that writes several rows under one entry, and notifies
/// [`CHANNEL`] on commit; returns the row id.
///
/// # Errors
///
/// Returns [`SettingsError`] when the insert fails.
pub async fn insert_under(
    tx: &mut PgConnection,
    new: NewRow<'_>,
    appended: Appended,
) -> Result<i64, SettingsError> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO setting (setting_group, schema_version, value, state, replaces, proposal, \
         proposer, approver, refuser, journal_seq, journal_entry) \
         VALUES ($1, $2, $3::jsonb, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id",
    )
    .bind(new.group)
    .bind(new.schema_version)
    .bind(new.value.get())
    .bind(new.state.name())
    .bind(new.replaces)
    .bind(new.proposal)
    .bind(new.proposer)
    .bind(new.approver)
    .bind(new.refuser)
    .bind(appended.seq)
    .bind(appended.entry_hash.as_slice())
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("SELECT pg_notify($1, $2)")
        .bind(CHANNEL)
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(id)
}

/// A settings step as its journal entry carries it.
#[derive(serde::Deserialize)]
struct StepEntry<'a> {
    step: String,
    group: String,
    schema_version: i32,
    replaces: Option<i64>,
    proposal: Option<i64>,
    proposer: String,
    approver: Option<String>,
    refuser: Option<String>,
    #[serde(borrow)]
    value: &'a RawValue,
}

/// A settings migration as its journal entry carries it.
#[derive(serde::Deserialize)]
struct MigrationEntry<'a> {
    group: String,
    to: i32,
    #[serde(borrow)]
    value: &'a RawValue,
}

/// The settings seed as its journal entry carries it.
#[derive(serde::Deserialize)]
struct SeedEntry<'a> {
    schema_version: i32,
    #[serde(borrow)]
    groups: Vec<(String, &'a RawValue)>,
}

/// The proposer and approver of a seed and a migration.
pub const MIGRATE: &str = "ferrotask migrate";

/// Applies the settings change of a replayed journal entry, of type `kind`,
/// under its original sequence `seq` and hash (`docs/architecture.md`
/// section 25.1, step 2).
///
/// # Errors
///
/// Returns [`SettingsError::Entry`] for an entry that does not read as its
/// change, [`SettingsError::UnknownState`] for an unknown step, and
/// [`SettingsError::Store`] when an insert fails.
pub async fn replay(
    tx: &mut PgConnection,
    kind: EntryType,
    entry: &RawValue,
    seq: i64,
    entry_hash: &[u8; 32],
) -> Result<(), SettingsError> {
    let appended = Appended {
        seq,
        entry_hash: *entry_hash,
    };
    match kind {
        EntryType::Setting => {
            let step: StepEntry<'_> =
                serde_json::from_str(entry.get()).map_err(SettingsError::Entry)?;
            let state = State::named(&step.step).ok_or(SettingsError::UnknownState)?;
            insert_under(
                tx,
                NewRow {
                    group: &step.group,
                    schema_version: step.schema_version,
                    value: step.value,
                    state,
                    replaces: step.replaces,
                    proposal: step.proposal,
                    proposer: &step.proposer,
                    approver: step.approver.as_deref(),
                    refuser: step.refuser.as_deref(),
                },
                appended,
            )
            .await?;
        }
        EntryType::SettingsMigration => {
            let migration: MigrationEntry<'_> =
                serde_json::from_str(entry.get()).map_err(SettingsError::Entry)?;
            let replaces = current_in(tx, &migration.group).await?.map(|row| row.id);
            insert_under(
                tx,
                NewRow {
                    group: &migration.group,
                    schema_version: migration.to,
                    value: migration.value,
                    state: State::Approved,
                    replaces,
                    proposal: None,
                    proposer: MIGRATE,
                    approver: Some(MIGRATE),
                    refuser: None,
                },
                appended,
            )
            .await?;
        }
        EntryType::SettingsSeed => {
            let seed: SeedEntry<'_> =
                serde_json::from_str(entry.get()).map_err(SettingsError::Entry)?;
            for (group, value) in &seed.groups {
                insert_under(
                    tx,
                    NewRow {
                        group,
                        schema_version: seed.schema_version,
                        value,
                        state: State::Approved,
                        replaces: None,
                        proposal: None,
                        proposer: MIGRATE,
                        approver: Some(MIGRATE),
                        refuser: None,
                    },
                    appended,
                )
                .await?;
            }
        }
        _ => return Err(SettingsError::NotSettings),
    }
    Ok(())
}
