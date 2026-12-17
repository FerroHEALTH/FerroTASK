// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What an artefact's approval state lets start, its retirement, and the A2b
//! grant that may act on it (`docs/architecture.md` sections 7.2, 10.2 and
//! 25.10).
//!
//! There is no live migration: a running execution finishes on the
//! definition version it was created for, and a new version applies to new
//! executions. Retiring an artefact stops new executions and new
//! evaluations from hooks and the API; an execution already running
//! continues, a decision call inside one still evaluating the retired
//! module, since a running execution never asks for admission. Every A2b
//! grant on the retired hash stops with the retirement. A retirement and an
//! admission take the artefact's lock, so no new execution is admitted once
//! a retirement has committed. No specification governs this: FerroTASK's own
//! design.

use std::collections::BTreeMap;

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

/// A new use of an artefact that asks for admission. A running execution
/// never asks: it continues on the definition version it was created for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// A new work plan execution of it, a replacement's included.
    NewExecution,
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
    /// The artefact is approved already.
    #[error("the artefact is approved already")]
    Approved,
    /// The approver uploaded the artefact, or a grant's approver is one of
    /// its named authors (section 10.2).
    #[error("the approver uploaded or authored the artefact")]
    SelfApproval,
    /// No grant in force has the id.
    #[error("no grant in force has the id")]
    NoGrant,
    /// A lifecycle move the artefact's state does not admit (PROC 2.0.0
    /// draft, "Versioning").
    #[error("the artefact's lifecycle state is moved already")]
    LifecycleMoved,
    /// An approval row names a state this build does not know.
    #[error("an approval row names the unknown state {0:?}")]
    State(String),
    /// The retirement's journal entry could not be encoded, or a replayed
    /// one does not read.
    #[error("the retirement's journal entry could not be encoded or read")]
    Entry(#[source] serde_json::Error),
    /// A replayed retirement entry names no 32-byte artefact hash.
    #[error("the retirement's journal entry names no artefact hash")]
    ArtefactHash,
    /// The journal outbox write failed.
    #[error("the retirement's journal entry")]
    Journal(#[from] JournalError),
    /// The store refused a statement.
    #[error("the artefact statement failed")]
    Store(#[from] sqlx::Error),
    /// An approval's action classes do not read.
    #[error("an approval's action classes do not read")]
    Classes(#[source] serde_json::Error),
    /// A stored definition a work plan execution runs is no work plan.
    #[error("the stored definition is no WORK_PLAN")]
    Definition(#[source] serde_json::Error),
    /// A stored artefact's `description` does not read.
    #[error("the stored artefact's description does not read")]
    Description(#[source] serde_json::Error),
}

/// Takes the artefact's lock for the transaction: shared for an admission,
/// exclusive for a retirement.
pub(crate) async fn lock(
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
        (ApprovalState::Approved, Use::NewExecution | Use::Evaluation | Use::Deployment) => Ok(()),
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
#[derive(serde::Serialize, serde::Deserialize)]
struct RetiredEntry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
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
    let entry = serde_json::value::to_raw_value(&RetiredEntry {
        kind: EntryType::Retirement.name(),
        artefact: hex::encode(retirement.artefact),
        retirer: retirement.retirer,
        role: retirement.role,
        reason: retirement.reason,
        risk_reference: retirement.risk_reference,
    })
    .map_err(ArtefactError::Entry)?;
    let appended = append(tx, signer, &entry, view).await?;
    insert_retired(tx, retirement, &appended.entry_hash).await?;
    Ok(appended.seq)
}

/// Appends the `retired` approval row of `retirement`, covering the classes
/// and OPT hashes of the approval it ends, under the entry `entry_hash`.
async fn insert_retired(
    conn: &mut PgConnection,
    retirement: &Retirement<'_>,
    entry_hash: &[u8; 32],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, \
         risk_reference, action_classes, operation_signatures, template_hashes, journal_entry) \
         SELECT artefact_hash, 'retired', $2, $3, $4, $5, action_classes, operation_signatures, \
         template_hashes, $6 \
         FROM approval WHERE artefact_hash = $1 ORDER BY approval_id DESC LIMIT 1",
    )
    .bind(retirement.artefact.as_slice())
    .bind(retirement.retirer)
    .bind(retirement.role)
    .bind(retirement.reason)
    .bind(retirement.risk_reference)
    .bind(entry_hash.as_slice())
    .execute(conn)
    .await?;
    Ok(())
}

/// Retires again, under its original entry `entry_hash`, the artefact a
/// replayed `artefact_retired` entry names, and returns whether it was
/// retired (`docs/architecture.md` section 25.1, step 2).
///
/// Only an approved artefact is retired. One the restored store does not
/// hold, as when the replay refused its upload, holds no approval or is
/// retired already starts nothing, so the entry applies no change.
///
/// # Errors
///
/// Returns [`ArtefactError::Entry`] or [`ArtefactError::ArtefactHash`] for
/// an entry that does not read, [`ArtefactError::State`] for an approval
/// state this build does not know, and [`ArtefactError::Store`] when a
/// statement fails.
pub async fn replay(
    conn: &mut PgConnection,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, ArtefactError> {
    let read: RetiredEntry<'_> = serde_json::from_str(entry.get()).map_err(ArtefactError::Entry)?;
    let artefact: [u8; 32] = hex::decode(&read.artefact)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(ArtefactError::ArtefactHash)?;
    lock(conn, &artefact, true).await?;
    match state(conn, &artefact).await {
        Ok(ApprovalState::Approved) => {}
        Ok(ApprovalState::Draft | ApprovalState::Retired) | Err(ArtefactError::Unknown) => {
            return Ok(false);
        }
        Err(other) => return Err(other),
    }
    insert_retired(
        conn,
        &Retirement {
            artefact: &artefact,
            retirer: read.retirer,
            role: read.role,
            reason: read.reason,
            risk_reference: read.risk_reference,
        },
        entry_hash,
    )
    .await?;
    Ok(true)
}

/// An A2b grant as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldGrant {
    /// The `automation_grant` row id.
    pub id: i64,
    /// The A2b actions granted.
    pub actions: Vec<String>,
    /// For `priority`, the plan items whose priority it covers.
    pub tasks: Vec<String>,
    /// For `score`, the outputs it covers.
    pub outputs: Vec<String>,
    /// Who enabled it.
    pub approver: String,
}

/// Returns the OPT hashes the latest approval of `artefact` covers, the
/// program its grants are looked up on; empty for an artefact with no
/// approval.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails and
/// [`ArtefactError::ArtefactHash`] for a stored hash that is not 32 bytes.
pub async fn approved_templates(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
) -> Result<Vec<[u8; 32]>, ArtefactError> {
    let hashes: Option<Vec<Vec<u8>>> = sqlx::query_scalar(
        "SELECT template_hashes FROM approval WHERE artefact_hash = $1 \
         ORDER BY approval_id DESC LIMIT 1",
    )
    .bind(artefact.as_slice())
    .fetch_optional(conn)
    .await?;
    hashes
        .unwrap_or_default()
        .into_iter()
        .map(|hash| <[u8; 32]>::try_from(hash).map_err(|_short| ArtefactError::ArtefactHash))
        .collect()
}

/// Returns the action class the latest approval of `artefact` confirmed
/// for each of its outputs and actions, by name (section 10.1); empty for
/// an artefact with no approval.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails, and
/// [`ArtefactError::Classes`] when the stored classes do not read.
pub async fn action_classes(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
) -> Result<BTreeMap<String, String>, ArtefactError> {
    let classes: Option<String> = sqlx::query_scalar(
        "SELECT action_classes::text FROM approval WHERE artefact_hash = $1 \
         ORDER BY approval_id DESC LIMIT 1",
    )
    .bind(artefact.as_slice())
    .fetch_optional(conn)
    .await?;
    match classes {
        Some(text) => serde_json::from_str(&text).map_err(ArtefactError::Classes),
        None => Ok(BTreeMap::new()),
    }
}

/// Returns the signature the latest approval of `artefact` recorded for
/// each called operation, by `service/operation`; empty for an artefact
/// with no approval.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails, and
/// [`ArtefactError::Classes`] when the stored signatures do not read.
pub async fn operation_signatures(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
) -> Result<BTreeMap<String, String>, ArtefactError> {
    let signatures: Option<String> = sqlx::query_scalar(
        "SELECT operation_signatures::text FROM approval WHERE artefact_hash = $1 \
         ORDER BY approval_id DESC LIMIT 1",
    )
    .bind(artefact.as_slice())
    .fetch_optional(conn)
    .await?;
    match signatures {
        Some(text) => serde_json::from_str(&text).map_err(ArtefactError::Classes),
        None => Ok(BTreeMap::new()),
    }
}

/// An `automation_grant` row as [`grant`] reads it: its id, actions,
/// tasks, outputs and approver.
type GrantRow = (i64, Vec<String>, Vec<String>, Vec<String>, String);

/// Returns the A2b grant that may act on a program of `artefact`, for the
/// output `output` when one is named.
///
/// It is the latest grant in force on exactly the program compiled against
/// `templates`, the OPT hashes in any order, that names `output` among its
/// outputs, while the artefact is approved. A retired artefact has none,
/// so a retirement stops every grant on its hash (section 25.10).
///
/// # Errors
///
/// Returns the errors of [`state`].
pub async fn grant(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
    templates: &[[u8; 32]],
    output: Option<&str>,
) -> Result<Option<HeldGrant>, ArtefactError> {
    if state(conn, artefact).await? != ApprovalState::Approved {
        return Ok(None);
    }
    let key: Vec<&[u8]> = templates.iter().map(<[u8; 32]>::as_slice).collect();
    let row: Option<GrantRow> = sqlx::query_as(
        "SELECT grant_id, actions, tasks, outputs, approver FROM automation_grant g \
         WHERE artefact_hash = $1 AND template_hashes @> $2 AND template_hashes <@ $2 \
         AND cardinality(template_hashes) = cardinality($2) AND state = 'enabled' \
         AND ($3::text IS NULL OR $3 = ANY (outputs)) \
         AND NOT EXISTS (SELECT FROM automation_grant w WHERE w.withdraws = g.grant_id) \
         ORDER BY grant_id DESC LIMIT 1",
    )
    .bind(artefact.as_slice())
    .bind(key)
    .bind(output)
    .fetch_optional(conn)
    .await?;
    Ok(
        row.map(|(id, actions, tasks, outputs, approver)| HeldGrant {
            id,
            actions,
            tasks,
            outputs,
            approver,
        }),
    )
}

/// Returns whether the grant `grant_id` is withdrawn.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails.
pub async fn withdrawn(conn: &mut PgConnection, grant_id: i64) -> Result<bool, ArtefactError> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM automation_grant WHERE withdraws = $1)")
            .bind(grant_id)
            .fetch_one(conn)
            .await?,
    )
}
