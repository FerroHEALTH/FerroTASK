// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal-backed rows of approvals, grants and withdrawals: each
//! insert under its entry, and the reads a check makes before one.

use super::{Approval, Enabling, Withdrawal};
use crate::artefact::ArtefactError;
use sqlx::PgConnection;

/// Appends the `withdrawn` row of `withdrawal`, with the grant's facts,
/// under the entry `entry_hash`.
pub(super) async fn insert_withdrawal(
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

/// Returns the artefact and enabling entry of the `enabled` grant
/// `grant_id`, when it is the row in force on its program.
pub(super) async fn in_force(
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

/// Inserts the `enabled` row of `enabling` on `templates` under the entry
/// `entry_hash` and returns its id.
pub(super) async fn insert_grant(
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

/// Returns the OPT hashes of the latest approval of `artefact`.
pub(super) async fn approved_templates(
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

/// Appends the `approved` row of `approval` under the entry `entry_hash`.
pub(super) async fn insert_approval(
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
