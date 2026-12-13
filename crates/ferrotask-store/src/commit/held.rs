// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The commit points a halt holds, as an operator lists them
//! (`docs/architecture.md` section 25.10). No specification governs the
//! listing: our own design.

use sqlx::PgPool;
use uuid::Uuid;

use super::CommitPointError;
use crate::page::Window;

/// A held point as an operator sees it: no EHR id and no composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldPoint {
    /// The point's id.
    pub commit_id: Uuid,
    /// The content hash of the artefact that generated it.
    pub artefact_hash: Vec<u8>,
    /// The template its composition is of.
    pub template_id: String,
    /// The CDR's status on the attempt that held it, if any.
    pub cdr_status: Option<i16>,
    /// The refusal class of that attempt, if any.
    pub refusal_class: Option<String>,
    /// The request id that attempt sent, if any.
    pub request_id: Option<String>,
}

/// Returns the held points `window` selects, by id (`docs/architecture.md`
/// section 25.10).
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the read fails.
pub async fn points(pool: &PgPool, window: Window) -> Result<Vec<HeldPoint>, CommitPointError> {
    type HeldRow = (
        Uuid,
        Vec<u8>,
        String,
        Option<i16>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<HeldRow> = window
        .bind(sqlx::query_as(
            "SELECT commit_id, artefact_hash, template_id, cdr_status, refusal_class, request_id \
             FROM commit_point WHERE commit_state = 'held' ORDER BY commit_id OFFSET $1 LIMIT $2",
        ))
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(
            |(commit_id, artefact_hash, template_id, cdr_status, refusal_class, request_id)| {
                HeldPoint {
                    commit_id,
                    artefact_hash,
                    template_id,
                    cdr_status,
                    refusal_class,
                    request_id,
                }
            },
        )
        .collect())
}
