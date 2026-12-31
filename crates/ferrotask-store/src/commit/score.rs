// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Whether an unattended score is due, and under which iteration of its
//! cause (`docs/architecture.md` section 9.4).
//!
//! A cause that made the newest score of its subject, module and output is
//! done: the score stands, waits, or was removed by a person. A cause that
//! made an older one is due again, since another score has stood in its
//! place. No specification governs this: our own design.

use sqlx::PgPool;
use uuid::Uuid;

use super::CommitPointError;

/// A score that an evaluation gave: whose, of what, and why.
#[derive(Debug, Clone, Copy)]
pub struct Due<'a> {
    /// The subject's key.
    pub key_id: Uuid,
    /// The content hash of the module.
    pub module: &'a [u8; 32],
    /// The output.
    pub output: &'a str,
    /// The cause, the first field of the commit key.
    pub cause: Uuid,
}

/// The scores of one subject, module and output, newest first. Another
/// version of the module counts, but not while a deployment serves it: then
/// both versions write their own.
const SCORES: &str = "WITH score AS ( \
       SELECT split_part(p.commit_key, '::', 1) AS cause, \
         split_part(p.commit_key, '::', 4)::bigint AS iteration, \
         p.commit_state, p.created_at, p.commit_id \
       FROM commit_point p \
       JOIN artefact a ON a.content_hash = p.artefact_hash \
       JOIN artefact m ON m.content_hash = $2 \
       WHERE p.key_id = $1 AND p.decision_uid IS NOT NULL \
         AND split_part(p.commit_key, '::', 2) = $3 \
         AND (p.artefact_hash = $2 OR ( \
           a.namespace IS NOT DISTINCT FROM m.namespace AND a.concept = m.concept \
           AND NOT EXISTS ( \
             SELECT FROM (SELECT DISTINCT ON (deployment_id) artefact_hash, withdrawn \
               FROM deployment ORDER BY deployment_id, version DESC) d \
             WHERE d.artefact_hash = p.artefact_hash AND NOT d.withdrawn))))";

/// Returns the iteration `due` is written under, or `None` when its cause
/// made the newest score.
///
/// A discarded point is the newest for its own cause alone: the score below
/// it still stands in the record.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the statement fails.
pub async fn iteration(pool: &PgPool, due: Due<'_>) -> Result<Option<u32>, CommitPointError> {
    let (newest, next): (bool, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SCORES} SELECT EXISTS ( \
           (SELECT 1 FROM (SELECT cause FROM score \
              ORDER BY created_at DESC, commit_id DESC LIMIT 1) n WHERE n.cause = $4) \
           UNION ALL \
           (SELECT 1 FROM (SELECT cause FROM score WHERE commit_state <> 'discarded' \
              ORDER BY created_at DESC, commit_id DESC LIMIT 1) n WHERE n.cause = $4)), \
         COALESCE((SELECT max(iteration) FROM score WHERE cause = $4), 0) + 1"
    )))
    .bind(due.key_id)
    .bind(due.module.as_slice())
    .bind(due.output)
    .bind(due.cause.to_string())
    .fetch_one(pool)
    .await?;
    if newest {
        return Ok(None);
    }
    u32::try_from(next)
        .map(Some)
        .map_err(|_range| CommitPointError::Iteration)
}
