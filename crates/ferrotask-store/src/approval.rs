// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An artefact's approval, its A2b grants and their withdrawal, and their
//! replay (`docs/architecture.md` sections 8.1, 8.5, 10.2 and 25.1).
//!
//! Each step is one transaction with its signed journal entry.
//! An approval covers the artefact's content hash and the OPTs it compiled
//! against at its upload, and records the action classes the approver
//! confirmed. A grant covers the program the latest approval names, and a
//! withdrawal is a row of its own on the same program, so the grant in
//! force is the latest row. Each step takes the artefact's exclusive lock,
//! so an approval, a grant, a withdrawal and a retirement of one artefact
//! never interleave. A replayed entry names a grant by the hash of the
//! entry that enabled it, which a replay keeps, and applies no change once
//! its artefact or grant is gone or in another state. No specification
//! governs this: FerroTASK's own design.

use std::collections::BTreeMap;

use serde_json::value::RawValue;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::artefact::{ApprovalState, ArtefactError, lock, state};
use crate::journal::{Appended, EntryType, JournalSigner, SinkView, append};
use crate::page::Window;

/// An approval of a draft artefact.
#[derive(Debug, Clone, Copy)]
pub struct Approval<'a> {
    /// The artefact's content hash.
    pub artefact: &'a [u8; 32],
    /// Who approves it.
    pub approver: &'a str,
    /// The approver's role.
    pub role: &'a str,
    /// Why.
    pub reason: &'a str,
    /// The customer's risk assessment reference.
    pub risk_reference: &'a str,
    /// The confirmed action class of every output by its name, and of every
    /// called operation by `service/operation`.
    pub action_classes: &'a BTreeMap<String, String>,
    /// The signature of every called operation by `service/operation`, as
    /// the `systems` setting declared it when it was confirmed.
    pub operation_signatures: &'a BTreeMap<String, String>,
}

/// The `approval` entry of the control-plane journal.
#[derive(serde::Serialize, serde::Deserialize)]
struct ApprovalEntry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    artefact: String,
    approver: &'a str,
    role: &'a str,
    reason: &'a str,
    risk_reference: &'a str,
    action_classes: BTreeMap<String, String>,
    operation_signatures: BTreeMap<String, String>,
    templates: Vec<String>,
}

/// Returns the OPT hashes `artefact` compiled against at its upload, in
/// hash order.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails.
pub async fn templates(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
) -> Result<Vec<[u8; 32]>, ArtefactError> {
    let rows: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT template_hash FROM artefact_template WHERE artefact_hash = $1 \
         ORDER BY template_hash",
    )
    .bind(artefact.as_slice())
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|row| <[u8; 32]>::try_from(row).map_err(|_short| ArtefactError::ArtefactHash))
        .collect()
}

/// Reads the hexadecimal hash `text` as 32 bytes.
fn hash32(text: &str) -> Result<[u8; 32], ArtefactError> {
    hex::decode(text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(ArtefactError::ArtefactHash)
}

/// Encodes an entry and appends it inside `tx`.
async fn appended(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    entry: &impl serde::Serialize,
) -> Result<Appended, ArtefactError> {
    let entry = serde_json::to_string(entry)
        .and_then(RawValue::from_string)
        .map_err(ArtefactError::Entry)?;
    Ok(append(tx, signer, &entry, view).await?)
}

/// Approves the draft `approval.artefact` inside `tx` and returns the
/// entry's sequence.
///
/// # Errors
///
/// Returns [`ArtefactError::Approved`] when the artefact is approved
/// already, [`ArtefactError::Retired`] when it is retired,
/// [`ArtefactError::SelfApproval`] when the approver uploaded it, a
/// [`ArtefactError::Journal`] when the journal refuses the change (safe
/// mode included), and the errors of [`state`].
pub async fn approve(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    approval: &Approval<'_>,
) -> Result<i64, ArtefactError> {
    lock(tx, approval.artefact, true).await?;
    match state(tx, approval.artefact).await? {
        ApprovalState::Draft => {}
        ApprovalState::Approved => return Err(ArtefactError::Approved),
        ApprovalState::Retired => return Err(ArtefactError::Retired),
    }
    let uploader: String =
        sqlx::query_scalar("SELECT uploader FROM artefact WHERE content_hash = $1")
            .bind(approval.artefact.as_slice())
            .fetch_one(&mut **tx)
            .await?;
    if uploader == approval.approver {
        return Err(ArtefactError::SelfApproval);
    }
    let templates = templates(tx, approval.artefact).await?;
    let written = appended(
        tx,
        signer,
        view,
        &ApprovalEntry {
            kind: EntryType::Approval.name(),
            artefact: hex::encode(approval.artefact),
            approver: approval.approver,
            role: approval.role,
            reason: approval.reason,
            risk_reference: approval.risk_reference,
            action_classes: approval.action_classes.clone(),
            operation_signatures: approval.operation_signatures.clone(),
            templates: templates.iter().map(hex::encode).collect(),
        },
    )
    .await?;
    insert_approval(tx, approval, &templates, &written.entry_hash).await?;
    Ok(written.seq)
}

/// Appends the `approved` row of `approval` under the entry `entry_hash`.
async fn insert_approval(
    conn: &mut PgConnection,
    approval: &Approval<'_>,
    templates: &[[u8; 32]],
    entry_hash: &[u8; 32],
) -> Result<(), ArtefactError> {
    let classes = serde_json::to_value(approval.action_classes).map_err(ArtefactError::Entry)?;
    let signatures =
        serde_json::to_value(approval.operation_signatures).map_err(ArtefactError::Entry)?;
    let templates: Vec<&[u8]> = templates.iter().map(<[u8; 32]>::as_slice).collect();
    sqlx::query(
        "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, \
         risk_reference, action_classes, operation_signatures, template_hashes, journal_entry) \
         VALUES ($1, 'approved', $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(approval.artefact.as_slice())
    .bind(approval.approver)
    .bind(approval.role)
    .bind(approval.reason)
    .bind(approval.risk_reference)
    .bind(classes)
    .bind(signatures)
    .bind(templates)
    .bind(entry_hash.as_slice())
    .execute(conn)
    .await?;
    Ok(())
}

/// Approves again the artefact a replayed `approval` entry names.
///
/// It applies under the original entry `entry_hash` and returns whether it
/// approved (`docs/architecture.md` section 25.1, step 2): only a draft the
/// restored store holds is approved.
///
/// # Errors
///
/// Returns [`ArtefactError::Entry`] or [`ArtefactError::ArtefactHash`] for
/// an entry that does not read, and [`ArtefactError::Store`] when a
/// statement fails.
pub async fn replay_approval(
    conn: &mut PgConnection,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, ArtefactError> {
    let read: ApprovalEntry<'_> =
        serde_json::from_str(entry.get()).map_err(ArtefactError::Entry)?;
    let artefact = hash32(&read.artefact)?;
    let templates = read
        .templates
        .iter()
        .map(|text| hash32(text))
        .collect::<Result<Vec<_>, _>>()?;
    lock(conn, &artefact, true).await?;
    match state(conn, &artefact).await {
        Ok(ApprovalState::Draft) => {}
        Ok(ApprovalState::Approved | ApprovalState::Retired) | Err(ArtefactError::Unknown) => {
            return Ok(false);
        }
        Err(other) => return Err(other),
    }
    insert_approval(
        conn,
        &Approval {
            artefact: &artefact,
            approver: read.approver,
            role: read.role,
            reason: read.reason,
            risk_reference: read.risk_reference,
            action_classes: &read.action_classes,
            operation_signatures: &read.operation_signatures,
        },
        &templates,
        entry_hash,
    )
    .await?;
    Ok(true)
}

/// An A2b grant to enable on the program the latest approval of an
/// artefact names.
#[derive(Debug, Clone, Copy)]
pub struct Enabling<'a> {
    /// The artefact's content hash.
    pub artefact: &'a [u8; 32],
    /// The A2b actions granted: `score`, or `priority` on a work plan
    /// definition.
    pub actions: &'a [String],
    /// For `priority`, the plan items whose priority the grant covers.
    pub tasks: &'a [String],
    /// For `score`, the outputs the grant covers.
    pub outputs: &'a [String],
    /// Who enables it.
    pub approver: &'a str,
    /// Why.
    pub reason: &'a str,
    /// The customer's risk assessment reference.
    pub risk_reference: &'a str,
    /// The GDPR Art 22(2) ground, as `ART22_GROUND` spells it.
    pub art22_ground: &'a str,
    /// The GDPR Art 9(2) ground, as `ART9_GROUND` spells it.
    pub art9_ground: &'a str,
    /// The reference to the suitable measures.
    pub measures_reference: &'a str,
    /// The reference to the controller's Art 35 assessment.
    pub dpia_reference: &'a str,
}

/// The `grant_enabled` entry of the control-plane journal.
#[derive(serde::Serialize, serde::Deserialize)]
struct GrantEntry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    artefact: String,
    templates: Vec<String>,
    actions: Vec<String>,
    tasks: Vec<String>,
    #[serde(default)]
    outputs: Vec<String>,
    approver: &'a str,
    reason: &'a str,
    risk_reference: &'a str,
    art22_ground: &'a str,
    art9_ground: &'a str,
    measures_reference: &'a str,
    dpia_reference: &'a str,
}

/// A grant enabled: its row id and the entry's sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enabled {
    /// The `automation_grant` row id.
    pub grant_id: i64,
    /// The entry's sequence.
    pub seq: i64,
}

/// Returns the OPT hashes of the latest approval of `artefact`.
async fn approved_templates(
    conn: &mut PgConnection,
    artefact: &[u8; 32],
) -> Result<Vec<[u8; 32]>, ArtefactError> {
    let rows: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT unnest(template_hashes) FROM (SELECT template_hashes FROM approval \
         WHERE artefact_hash = $1 ORDER BY approval_id DESC LIMIT 1) latest",
    )
    .bind(artefact.as_slice())
    .fetch_all(conn)
    .await?;
    let mut hashes = rows
        .into_iter()
        .map(|row| <[u8; 32]>::try_from(row).map_err(|_short| ArtefactError::ArtefactHash))
        .collect::<Result<Vec<_>, _>>()?;
    hashes.sort_unstable();
    Ok(hashes)
}

/// Enables `enabling` inside `tx` on the program the artefact's approval
/// covers.
///
/// # Errors
///
/// Returns [`ArtefactError::NotApproved`] for a draft,
/// [`ArtefactError::Retired`] for a retired artefact,
/// [`ArtefactError::SelfApproval`] when the approver uploaded it or is a
/// named author, a [`ArtefactError::Journal`] when the journal refuses the
/// change, and the errors of [`state`].
pub async fn enable(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    enabling: &Enabling<'_>,
) -> Result<Enabled, ArtefactError> {
    lock(tx, enabling.artefact, true).await?;
    match state(tx, enabling.artefact).await? {
        ApprovalState::Approved => {}
        ApprovalState::Draft => return Err(ArtefactError::NotApproved),
        ApprovalState::Retired => return Err(ArtefactError::Retired),
    }
    let (uploader, authors): (String, Vec<String>) =
        sqlx::query_as("SELECT uploader, authors FROM artefact WHERE content_hash = $1")
            .bind(enabling.artefact.as_slice())
            .fetch_one(&mut **tx)
            .await?;
    if uploader == enabling.approver || authors.iter().any(|author| author == enabling.approver) {
        return Err(ArtefactError::SelfApproval);
    }
    let templates = approved_templates(tx, enabling.artefact).await?;
    let written = appended(
        tx,
        signer,
        view,
        &GrantEntry {
            kind: EntryType::GrantEnabled.name(),
            artefact: hex::encode(enabling.artefact),
            templates: templates.iter().map(hex::encode).collect(),
            actions: enabling.actions.to_vec(),
            tasks: enabling.tasks.to_vec(),
            outputs: enabling.outputs.to_vec(),
            approver: enabling.approver,
            reason: enabling.reason,
            risk_reference: enabling.risk_reference,
            art22_ground: enabling.art22_ground,
            art9_ground: enabling.art9_ground,
            measures_reference: enabling.measures_reference,
            dpia_reference: enabling.dpia_reference,
        },
    )
    .await?;
    let grant_id = insert_grant(tx, enabling, &templates, &written.entry_hash).await?;
    Ok(Enabled {
        grant_id,
        seq: written.seq,
    })
}

/// Inserts the `enabled` row of `enabling` on `templates` under the entry
/// `entry_hash` and returns its id.
async fn insert_grant(
    conn: &mut PgConnection,
    enabling: &Enabling<'_>,
    templates: &[[u8; 32]],
    entry_hash: &[u8; 32],
) -> Result<i64, ArtefactError> {
    let templates: Vec<&[u8]> = templates.iter().map(<[u8; 32]>::as_slice).collect();
    Ok(sqlx::query_scalar(
        "INSERT INTO automation_grant (artefact_hash, state, actions, approver, reason, \
         risk_reference, art22_ground, art9_ground, measures_reference, dpia_reference, \
         journal_entry, template_hashes, tasks, outputs) \
         VALUES ($1, 'enabled', $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
         RETURNING grant_id",
    )
    .bind(enabling.artefact.as_slice())
    .bind(enabling.actions)
    .bind(enabling.approver)
    .bind(enabling.reason)
    .bind(enabling.risk_reference)
    .bind(enabling.art22_ground)
    .bind(enabling.art9_ground)
    .bind(enabling.measures_reference)
    .bind(enabling.dpia_reference)
    .bind(entry_hash.as_slice())
    .bind(templates)
    .bind(enabling.tasks)
    .bind(enabling.outputs)
    .fetch_one(conn)
    .await?)
}

/// Enables again the grant a replayed `grant_enabled` entry names.
///
/// It applies under the original entry `entry_hash` and returns whether it
/// enabled: only on an approved artefact whose approval covers the entry's
/// OPTs.
///
/// # Errors
///
/// Returns [`ArtefactError::Entry`] or [`ArtefactError::ArtefactHash`] for
/// an entry that does not read, and [`ArtefactError::Store`] when a
/// statement fails.
pub async fn replay_grant(
    conn: &mut PgConnection,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, ArtefactError> {
    let read: GrantEntry<'_> = serde_json::from_str(entry.get()).map_err(ArtefactError::Entry)?;
    let artefact = hash32(&read.artefact)?;
    let mut templates = read
        .templates
        .iter()
        .map(|text| hash32(text))
        .collect::<Result<Vec<_>, _>>()?;
    templates.sort_unstable();
    lock(conn, &artefact, true).await?;
    match state(conn, &artefact).await {
        Ok(ApprovalState::Approved) => {}
        Ok(ApprovalState::Draft | ApprovalState::Retired) | Err(ArtefactError::Unknown) => {
            return Ok(false);
        }
        Err(other) => return Err(other),
    }
    if approved_templates(conn, &artefact).await? != templates {
        return Ok(false);
    }
    insert_grant(
        conn,
        &Enabling {
            artefact: &artefact,
            actions: &read.actions,
            tasks: &read.tasks,
            outputs: &read.outputs,
            approver: read.approver,
            reason: read.reason,
            risk_reference: read.risk_reference,
            art22_ground: read.art22_ground,
            art9_ground: read.art9_ground,
            measures_reference: read.measures_reference,
            dpia_reference: read.dpia_reference,
        },
        &templates,
        entry_hash,
    )
    .await?;
    Ok(true)
}

/// A withdrawal of the grant in force.
#[derive(Debug, Clone, Copy)]
pub struct Withdrawal<'a> {
    /// The `automation_grant` row id of the grant.
    pub grant_id: i64,
    /// Who withdraws it.
    pub withdrawer: &'a str,
    /// Why.
    pub reason: &'a str,
}

/// The `grant_withdrawn` entry of the control-plane journal.
#[derive(serde::Serialize, serde::Deserialize)]
struct WithdrawnEntry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    artefact: String,
    grant: String,
    withdrawer: &'a str,
    reason: &'a str,
}

/// Returns the artefact and enabling entry of the `enabled` grant
/// `grant_id`, when it is the row in force on its program.
async fn in_force(
    conn: &mut PgConnection,
    grant_id: i64,
) -> Result<Option<([u8; 32], [u8; 32])>, ArtefactError> {
    let row: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT g.artefact_hash, g.journal_entry FROM automation_grant g \
         WHERE g.grant_id = $1 AND g.state = 'enabled' AND NOT EXISTS ( \
           SELECT 1 FROM automation_grant later WHERE later.artefact_hash = g.artefact_hash \
           AND later.template_hashes @> g.template_hashes \
           AND later.template_hashes <@ g.template_hashes \
           AND cardinality(later.template_hashes) = cardinality(g.template_hashes) \
           AND later.grant_id > g.grant_id)",
    )
    .bind(grant_id)
    .fetch_optional(conn)
    .await?;
    row.map(|(artefact, entry)| {
        Ok((
            <[u8; 32]>::try_from(artefact).map_err(|_short| ArtefactError::ArtefactHash)?,
            <[u8; 32]>::try_from(entry).map_err(|_short| ArtefactError::ArtefactHash)?,
        ))
    })
    .transpose()
}

/// Withdraws the grant `withdrawal.grant_id` inside `tx` and returns the
/// entry's sequence.
///
/// # Errors
///
/// Returns [`ArtefactError::NoGrant`] when no grant in force has the id,
/// a [`ArtefactError::Journal`] when the journal refuses the change, and
/// [`ArtefactError::Store`] when a statement fails.
pub async fn withdraw(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    view: SinkView,
    withdrawal: &Withdrawal<'_>,
) -> Result<i64, ArtefactError> {
    let artefact: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT artefact_hash FROM automation_grant WHERE grant_id = $1")
            .bind(withdrawal.grant_id)
            .fetch_optional(&mut **tx)
            .await?;
    let artefact = artefact
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or(ArtefactError::NoGrant)?;
    lock(tx, &artefact, true).await?;
    let (_, grant_entry) = in_force(tx, withdrawal.grant_id)
        .await?
        .ok_or(ArtefactError::NoGrant)?;
    let written = appended(
        tx,
        signer,
        view,
        &WithdrawnEntry {
            kind: EntryType::GrantWithdrawn.name(),
            artefact: hex::encode(artefact),
            grant: hex::encode(grant_entry),
            withdrawer: withdrawal.withdrawer,
            reason: withdrawal.reason,
        },
    )
    .await?;
    insert_withdrawal(tx, withdrawal, &written.entry_hash).await?;
    Ok(written.seq)
}

/// Appends the `withdrawn` row of `withdrawal`, with the grant's facts,
/// under the entry `entry_hash`.
async fn insert_withdrawal(
    conn: &mut PgConnection,
    withdrawal: &Withdrawal<'_>,
    entry_hash: &[u8; 32],
) -> Result<(), ArtefactError> {
    sqlx::query(
        "INSERT INTO automation_grant (artefact_hash, state, withdraws, actions, approver, reason, \
         risk_reference, art22_ground, art9_ground, measures_reference, dpia_reference, \
         journal_entry, template_hashes, tasks, outputs) \
         SELECT artefact_hash, 'withdrawn', grant_id, actions, $2, $3, risk_reference, \
         art22_ground, art9_ground, measures_reference, dpia_reference, $4, template_hashes, \
         tasks, outputs \
         FROM automation_grant WHERE grant_id = $1",
    )
    .bind(withdrawal.grant_id)
    .bind(withdrawal.withdrawer)
    .bind(withdrawal.reason)
    .bind(entry_hash.as_slice())
    .execute(conn)
    .await?;
    Ok(())
}

/// Withdraws again the grant a replayed `grant_withdrawn` entry names.
///
/// The entry names the grant by its enabling entry. It applies under the
/// original entry `entry_hash` and returns whether it withdrew: only a
/// grant still in force.
///
/// # Errors
///
/// Returns [`ArtefactError::Entry`] or [`ArtefactError::ArtefactHash`] for
/// an entry that does not read, and [`ArtefactError::Store`] when a
/// statement fails.
pub async fn replay_withdrawal(
    conn: &mut PgConnection,
    entry: &RawValue,
    entry_hash: &[u8; 32],
) -> Result<bool, ArtefactError> {
    let read: WithdrawnEntry<'_> =
        serde_json::from_str(entry.get()).map_err(ArtefactError::Entry)?;
    let artefact = hash32(&read.artefact)?;
    let grant = hash32(&read.grant)?;
    lock(conn, &artefact, true).await?;
    let grant_id: Option<i64> =
        sqlx::query_scalar("SELECT grant_id FROM automation_grant WHERE journal_entry = $1")
            .bind(grant.as_slice())
            .fetch_optional(&mut *conn)
            .await?;
    let Some(grant_id) = grant_id else {
        return Ok(false);
    };
    if in_force(conn, grant_id).await?.is_none() {
        return Ok(false);
    }
    insert_withdrawal(
        conn,
        &Withdrawal {
            grant_id,
            withdrawer: read.withdrawer,
            reason: read.reason,
        },
        entry_hash,
    )
    .await?;
    Ok(true)
}

/// One `approval` row, as a listing names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRow {
    /// The row id.
    pub id: i64,
    /// The artefact's content hash.
    pub artefact: Vec<u8>,
    /// `approved` or `retired`.
    pub state: String,
    /// Who approved or retired it.
    pub approver: String,
    /// Their role.
    pub role: String,
    /// When, in microseconds since the Unix epoch.
    pub at_micros: i64,
    /// Why.
    pub reason: String,
    /// The risk assessment reference.
    pub risk_reference: String,
    /// The confirmed classes, as stored.
    pub action_classes: String,
    /// The OPT hashes covered.
    pub templates: Vec<Vec<u8>>,
}

/// Returns the approval rows `window` selects, of `artefact` when one is
/// named, newest first.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails.
pub async fn approvals(
    conn: &mut PgConnection,
    artefact: Option<&[u8; 32]>,
    window: Window,
) -> Result<Vec<ApprovalRow>, ArtefactError> {
    type Row = (
        i64,
        Vec<u8>,
        String,
        String,
        String,
        i64,
        String,
        String,
        String,
        Vec<Vec<u8>>,
    );
    let rows: Vec<Row> = window
        .bind(
            sqlx::query_as(
                "SELECT approval_id, artefact_hash, state, approver, approver_role, \
                 (extract(epoch FROM approved_at) * 1000000)::bigint, reason, risk_reference, \
                 action_classes::text, template_hashes FROM approval \
                 WHERE $1::bytea IS NULL OR artefact_hash = $1 ORDER BY approval_id DESC \
                 OFFSET $2 LIMIT $3",
            )
            .bind(artefact.map(<[u8; 32]>::as_slice)),
        )
        .fetch_all(conn)
        .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                artefact,
                state,
                approver,
                role,
                at_micros,
                reason,
                risk_reference,
                action_classes,
                templates,
            )| ApprovalRow {
                id,
                artefact,
                state,
                approver,
                role,
                at_micros,
                reason,
                risk_reference,
                action_classes,
                templates,
            },
        )
        .collect())
}

/// One `automation_grant` row, as a listing names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantRow {
    /// The row id.
    pub id: i64,
    /// The artefact's content hash.
    pub artefact: Vec<u8>,
    /// `enabled` or `withdrawn`.
    pub state: String,
    /// The grant a withdrawal withdraws.
    pub withdraws: Option<i64>,
    /// The A2b actions.
    pub actions: Vec<String>,
    /// Who enabled or withdrew it.
    pub approver: String,
    /// When, in microseconds since the Unix epoch.
    pub at_micros: i64,
    /// Why.
    pub reason: String,
    /// The risk assessment reference.
    pub risk_reference: String,
    /// The GDPR Art 22(2) ground.
    pub art22_ground: String,
    /// The GDPR Art 9(2) ground.
    pub art9_ground: String,
    /// The suitable-measures reference.
    pub measures_reference: String,
    /// The Art 35 assessment reference.
    pub dpia_reference: String,
    /// The OPT hashes covered.
    pub templates: Vec<Vec<u8>>,
    /// For `score`, the outputs covered.
    pub outputs: Vec<String>,
    /// For `priority`, the plan items covered.
    pub tasks: Vec<String>,
}

/// Returns the grant and withdrawal rows `window` selects, of `artefact`
/// when one is named, newest first.
///
/// # Errors
///
/// Returns [`ArtefactError::Store`] when the read fails.
pub async fn grants(
    conn: &mut PgConnection,
    artefact: Option<&[u8; 32]>,
    window: Window,
) -> Result<Vec<GrantRow>, ArtefactError> {
    let query = sqlx::query_as::<_, GrantTuple>(
        "SELECT grant_id, artefact_hash, state, withdraws, actions, approver, \
         (extract(epoch FROM granted_at) * 1000000)::bigint, reason, risk_reference, \
         art22_ground, art9_ground, measures_reference, dpia_reference, template_hashes, \
         outputs, tasks \
         FROM automation_grant WHERE $1::bytea IS NULL OR artefact_hash = $1 \
         ORDER BY grant_id DESC OFFSET $2 LIMIT $3",
    );
    let rows = window
        .bind(query.bind(artefact.map(<[u8; 32]>::as_slice)))
        .fetch_all(conn)
        .await?;
    Ok(rows.into_iter().map(GrantRow::from).collect())
}

/// A grant row as the query returns it.
type GrantTuple = (
    i64,
    Vec<u8>,
    String,
    Option<i64>,
    Vec<String>,
    String,
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    Vec<Vec<u8>>,
    Vec<String>,
    Vec<String>,
);

impl From<GrantTuple> for GrantRow {
    fn from(
        (
            id,
            artefact,
            state,
            withdraws,
            actions,
            approver,
            at_micros,
            reason,
            risk_reference,
            art22_ground,
            art9_ground,
            measures_reference,
            dpia_reference,
            templates,
            outputs,
            tasks,
        ): GrantTuple,
    ) -> Self {
        Self {
            id,
            artefact,
            state,
            withdraws,
            actions,
            approver,
            at_micros,
            reason,
            risk_reference,
            art22_ground,
            art9_ground,
            measures_reference,
            dpia_reference,
            templates,
            outputs,
            tasks,
        }
    }
}
