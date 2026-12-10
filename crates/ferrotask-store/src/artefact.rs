// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What an artefact's approval state lets start, its retirement, and the A2b
//! grant that may act on it (`docs/architecture.md` sections 7.2, 10.2 and
//! 25.10).
//!
//! There is no live migration: a running instance finishes on the artefact
//! version it was materialised from, and a new version applies to new
//! instances. Retiring an artefact stops new instances and new evaluations
//! from hooks and the API; an instance already running continues, a
//! `gdl2.evaluate` inside one still evaluating the retired guideline, since
//! a running instance never asks for admission. Every A2b grant on the
//! retired hash stops with the retirement. A retirement and an admission
//! take the artefact's lock, so no new instance is admitted once a
//! retirement has committed. No specification governs this: FerroTASK's own
//! design.

use serde_json::value::RawValue;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::journal::{EntryType, JournalError, JournalSigner, SinkView, append};

/// The first key of the two-key advisory lock on one artefact; the second
/// is a hash of the artefact's content hash.
pub const ARTEFACT_LOCK: i32 = 0x4654_4152;

/// The approval state of an artefact: its latest `approval` row (section
/// 8.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalState {
    /// Uploaded and not yet approved.
    Draft,
    /// Approved for use.
    Approved,
    /// Retired: no new instance or evaluation starts, and no grant acts.
    Retired,
}

impl ApprovalState {
    fn named(name: &str) -> Option<Self> {
        match name {
            "draft" => Some(Self::Draft),
            "approved" => Some(Self::Approved),
            "retired" => Some(Self::Retired),
            _ => None,
        }
    }
}

/// A new use of an artefact that asks for admission. A running instance
/// never asks: it continues on the artefact it was materialised from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// A new plan instance materialised from it, a restart's included.
    NewInstance,
    /// An evaluation a hook or the API asks for.
    Evaluation,
    /// A deployment that binds it to what it serves.
    Deployment,
}

/// An artefact read, admission, retirement or grant lookup that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ArtefactError {
    /// The store holds no artefact with the hash.
    #[error("the store holds no such artefact")]
    Unknown,
    /// The artefact is not approved yet.
    #[error("the artefact is not approved")]
    NotApproved,
    /// The artefact is retired.
    #[error("the artefact is retired")]
    Retired,
    /// An approval row names a state this build does not know.
    #[error("an approval row names the unknown state {0:?}")]
    State(String),
    /// The retirement's journal entry could not be encoded.
    #[error("the retirement's journal entry could not be encoded")]
    Entry(#[source] serde_json::Error),
    /// The journal outbox write failed.
    #[error("the retirement's journal entry")]
    Journal(#[from] JournalError),
    /// The store refused a statement.
    #[error("the artefact statement failed")]
    Store(#[from] sqlx::Error),
}

/// Takes the artefact's lock for the transaction: shared for an admission,
/// exclusive for a retirement.
async fn lock(
    tx: &mut PgConnection,
    artefact: &[u8; 32],
    exclusive: bool,
) -> Result<(), sqlx::Error> {
    let statement = if exclusive {
        "SELECT pg_advisory_xact_lock($1, hashtext(encode($2, 'hex')))"
    } else {
        "SELECT pg_advisory_xact_lock_shared($1, hashtext(encode($2, 'hex')))"
    };
    sqlx::query(statement)
        .bind(ARTEFACT_LOCK)
        .bind(artefact.as_slice())
        .execute(tx)
        .await?;
    Ok(())
}

/// Returns the approval state of `artefact`; one with no approval row yet
/// is a draft.
///
/// # Errors
///
/// Returns [`ArtefactError::Unknown`] for a hash the store does not hold,
/// [`ArtefactError::State`] for a state this build does not know, and
/// [`ArtefactError::Store`] when the read fails.
pub async fn state(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
) -> Result<ApprovalState, ArtefactError> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT (SELECT state FROM approval WHERE artefact_hash = a.content_hash \
         ORDER BY approval_id DESC LIMIT 1) FROM artefact a WHERE a.content_hash = $1",
    )
    .bind(artefact.as_slice())
    .fetch_optional(conn)
    .await?;
    match row {
        None => Err(ArtefactError::Unknown),
        Some((None,)) => Ok(ApprovalState::Draft),
        Some((Some(name),)) => ApprovalState::named(&name).ok_or(ArtefactError::State(name)),
    }
}

/// Admits a new use of `artefact` inside `tx`, holding the artefact's
/// shared lock until the transaction ends, so a retirement waits for it and
/// it never admits past a committed retirement.
///
/// # Errors
///
/// Returns [`ArtefactError::NotApproved`] for a draft,
/// [`ArtefactError::Retired`] for a retired artefact, and the errors of
/// [`state`].
pub async fn admit(
    tx: &mut PgConnection,
    artefact: &[u8; 32],
    usage: Use,
) -> Result<(), ArtefactError> {
    lock(tx, artefact, false).await?;
    match (state(tx, artefact).await?, usage) {
        (ApprovalState::Approved, Use::NewInstance | Use::Evaluation | Use::Deployment) => Ok(()),
        (ApprovalState::Draft, _) => Err(ArtefactError::NotApproved),
        (ApprovalState::Retired, _) => Err(ArtefactError::Retired),
    }
}

/// A retirement of an approved artefact.
#[derive(Debug, Clone, Copy)]
pub struct Retirement<'a> {
    /// The artefact's content hash.
    pub artefact: &'a [u8; 32],
    /// Who retires it.
    pub retirer: &'a str,
    /// The retirer's role.
    pub role: &'a str,
    /// Why.
    pub reason: &'a str,
    /// The customer's risk assessment reference.
    pub risk_reference: &'a str,
}

/// The retirement entry of the control-plane journal.
#[derive(serde::Serialize)]
struct RetiredEntry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    artefact: String,
    retirer: &'a str,
    role: &'a str,
    reason: &'a str,
    risk_reference: &'a str,
}

/// Retires an approved artefact inside `tx` and returns the entry's sequence.
///
/// It appends the `retired` approval row, covering the classes and OPT
/// hashes of the approval it ends, with its signed journal entry checked
/// against `view`.
///
/// # Errors
///
/// Returns [`ArtefactError::NotApproved`] when the artefact is a draft,
/// [`ArtefactError::Retired`] when it is retired already, a
/// [`ArtefactError::Journal`] when the journal refuses the change (safe
/// mode included), and the errors of [`state`].
pub async fn retire(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    retirement: &Retirement<'_>,
) -> Result<i64, ArtefactError> {
    lock(tx, retirement.artefact, true).await?;
    match state(tx, retirement.artefact).await? {
        ApprovalState::Approved => {}
        ApprovalState::Draft => return Err(ArtefactError::NotApproved),
        ApprovalState::Retired => return Err(ArtefactError::Retired),
    }
    let entry = serde_json::to_string(&RetiredEntry {
        kind: EntryType::Retirement.name(),
        artefact: hex::encode(retirement.artefact),
        retirer: retirement.retirer,
        role: retirement.role,
        reason: retirement.reason,
        risk_reference: retirement.risk_reference,
    })
    .and_then(RawValue::from_string)
    .map_err(ArtefactError::Entry)?;
    let appended = append(tx, signer, &entry, view).await?;
    sqlx::query(
        "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, \
         risk_reference, action_classes, template_hashes, journal_entry) \
         SELECT artefact_hash, 'retired', $2, $3, $4, $5, action_classes, template_hashes, $6 \
         FROM approval WHERE artefact_hash = $1 ORDER BY approval_id DESC LIMIT 1",
    )
    .bind(retirement.artefact.as_slice())
    .bind(retirement.retirer)
    .bind(retirement.role)
    .bind(retirement.reason)
    .bind(retirement.risk_reference)
    .bind(appended.entry_hash.as_slice())
    .execute(&mut **tx)
    .await?;
    Ok(appended.seq)
}

/// An A2b grant as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldGrant {
    /// The `automation_grant` row id.
    pub id: i64,
    /// The A2b actions granted.
    pub actions: Vec<String>,
    /// Who enabled it.
    pub approver: String,
}

/// Returns the A2b grant that may act on a program of `artefact`.
///
/// It is the latest grant on exactly the program compiled against
/// `templates`, the OPT hashes in any order, while the artefact is
/// approved. A retired artefact has
/// none, so a retirement stops every grant on its hash (section 25.10).
///
/// # Errors
///
/// Returns the errors of [`state`].
pub async fn grant(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
    templates: &[[u8; 32]],
) -> Result<Option<HeldGrant>, ArtefactError> {
    if state(conn, artefact).await? != ApprovalState::Approved {
        return Ok(None);
    }
    let key: Vec<&[u8]> = templates.iter().map(<[u8; 32]>::as_slice).collect();
    let row: Option<(i64, Vec<String>, String)> = sqlx::query_as(
        "SELECT grant_id, actions, approver FROM automation_grant \
         WHERE artefact_hash = $1 AND template_hashes @> $2 AND template_hashes <@ $2 \
         AND cardinality(template_hashes) = cardinality($2) ORDER BY grant_id DESC LIMIT 1",
    )
    .bind(artefact.as_slice())
    .bind(key)
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(id, actions, approver)| HeldGrant {
        id,
        actions,
        approver,
    }))
}
