// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The retention of the history and the decision records
//! (`docs/architecture.md` sections 8.1 and 8.5).
//!
//! A row expires at its recording instant plus the period the current
//! `retention` runtime setting gives it: the longest period of every entry
//! whose table group, artefact kind and data category match the row, or the
//! default period when none matches. The store's `history_expired` function
//! computes that from the setting row at the moment it runs, so a changed
//! period applies to the next purge. The retention role's [`purge`] deletes
//! expired rows, and the row-level policy holds it to segments a signed
//! anchor covers, oldest first. No specification governs this: our own
//! design.

use sqlx::PgPool;

/// The table group a retention period may name.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TableGroup {
    /// The history's events other than decision records.
    History,
    /// The decision records of section 8.4, value snapshots included: the
    /// rows of event kind [`DECISION_RECORD`](crate::history::DECISION_RECORD),
    /// and the contests and outcomes that join them.
    DecisionRecord,
}

/// Deletes the history rows past their retention that the retention role's
/// policy admits, pass after pass until a pass deletes nothing, and returns
/// how many went.
///
/// Each pass deletes the oldest anchored segment of each instance, so an
/// instance with several anchored segments loses them in turn. The
/// `history_segment` records whose rows all went are deleted after.
///
/// # Errors
///
/// Returns the failing statement's error; the pass it failed in deletes
/// nothing.
pub async fn purge(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let mut deleted: u64 = 0;
    loop {
        let pass = sqlx::query("DELETE FROM history WHERE history_expired(history)")
            .execute(pool)
            .await?
            .rows_affected();
        if pass == 0 {
            sqlx::query("DELETE FROM history_segment WHERE last_seq IS NOT NULL")
                .execute(pool)
                .await?;
            sqlx::query(
                "DELETE FROM hook_card WHERE NOT EXISTS \
                 (SELECT FROM history WHERE history.instance_id = hook_card.decision_uid)",
            )
            .execute(pool)
            .await?;
            return Ok(deleted);
        }
        deleted = deleted.saturating_add(pass);
    }
}
