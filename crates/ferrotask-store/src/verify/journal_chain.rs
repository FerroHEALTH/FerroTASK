// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The journal half of the verify step.
//!
//! It checks the sink's journal chain from the anchor that opens its oldest
//! remaining segment, and the entries the store marks published against the
//! sink's newest (`docs/architecture.md` section 8.5, "Verification"). No
//! specification governs this: our own design.

use sqlx::PgPool;

use crate::journal::replay::Keyring;
use crate::journal::segment::{ChainError, verify_chain};
use crate::sink::record::Record;
use crate::verify::{Finding, VerifyError};

/// Checks the journal entries of `records`, the sink's records in order,
/// under `keys`, and returns how many it checked.
pub(super) async fn check(
    pool: &PgPool,
    records: &[Record],
    keys: &Keyring,
    findings: &mut Vec<Finding>,
) -> Result<usize, VerifyError> {
    let mut entries = 0_usize;
    let mut sink_last = None;
    for record in records {
        if let Record::Journal(journal) = record {
            entries += 1;
            sink_last = sink_last.max(Some(journal.seq));
        }
    }
    match verify_chain(records, keys) {
        Ok(_) | Err(ChainError::Empty) => {}
        Err(refused) => findings.push(Finding::Journal(refused)),
    }
    let published: Option<i64> =
        sqlx::query_scalar("SELECT max(seq) FROM journal_outbox WHERE published_at IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if let Some(published) = published
        && Some(published) > sink_last
    {
        findings.push(Finding::JournalTruncated {
            published,
            sink_last,
        });
    }
    Ok(entries)
}
