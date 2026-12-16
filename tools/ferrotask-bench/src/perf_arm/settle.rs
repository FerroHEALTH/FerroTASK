// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The arm's wait for the work the server starts with to drain before the
//! gate's idle phase.
//!
//! The seeded notes are committed before the server starts, so its change
//! lane reads them from the feed once it serves. The arm counts the
//! database's transactions, `xact_commit` plus `xact_rollback` as the gate
//! does, and returns once the rate over each of [`QUIET_WINDOWS`]
//! consecutive windows of [`WINDOW`] is at most the plan's idle limit. A
//! server that never settles fails the arm after [`BOUND`]. What ran while
//! it settled is written to `settle-statements.tsv` beside the run's own
//! statements. No specification governs the arm: our own design.

use std::path::Path;
use std::time::Duration;

use ferrotask_store::store::Store;

use super::ArmError;

/// One measured window.
const WINDOW: Duration = Duration::from_secs(10);

/// The consecutive quiet windows that settle the arm.
const QUIET_WINDOWS: u32 = 3;

/// The longest the arm waits for the server to settle.
const BOUND: Duration = Duration::from_mins(15);

/// The transactions the database of `owner` has counted.
async fn transactions(owner: &Store) -> Result<i64, ArmError> {
    Ok(sqlx::query_scalar(
        "SELECT (xact_commit + xact_rollback)::bigint FROM pg_stat_database \
         WHERE datname = current_database()",
    )
    .fetch_one(owner.pool())
    .await?)
}

/// Whether `windows` ends in [`QUIET_WINDOWS`] rates of at most `limit`.
fn settled(windows: &[f64], limit: f64) -> bool {
    let quiet = usize::try_from(QUIET_WINDOWS).unwrap_or(usize::MAX);
    windows.len() >= quiet && windows.iter().rev().take(quiet).all(|rate| *rate <= limit)
}

/// Waits until the database of `owner` runs at most `limit` transactions a
/// second over [`QUIET_WINDOWS`] consecutive windows.
///
/// # Errors
///
/// Returns [`ArmError::NotSettled`] with the last rate when it does not
/// within [`BOUND`], and [`ArmError::Sql`] when a count fails.
async fn settle(owner: &Store, limit: f64) -> Result<(), ArmError> {
    let mut rates = Vec::new();
    let mut waited = Duration::ZERO;
    let mut before = transactions(owner).await?;
    while waited < BOUND {
        tokio::time::sleep(WINDOW).await;
        waited += WINDOW;
        let after = transactions(owner).await?;
        let counted = u32::try_from(after.saturating_sub(before)).unwrap_or(u32::MAX);
        rates.push(f64::from(counted) / WINDOW.as_secs_f64());
        before = after;
        if settled(&rates, limit) {
            return Ok(());
        }
    }
    Err(ArmError::NotSettled {
        rate: rates.last().copied().unwrap_or(f64::NAN),
        limit,
    })
}

/// Waits for the database of `owner` to settle under `limit`, writes the
/// statements that ran meanwhile to `settle-statements.tsv` in `out`, and
/// starts the run's statement count afresh.
///
/// # Errors
///
/// As [`settle`], and [`ArmError::Statements`] or [`ArmError::Io`] when
/// the statements cannot be counted or written.
pub(super) async fn quiet(owner: &Store, limit: f64, out: Option<&Path>) -> Result<(), ArmError> {
    ferrotask_testkit::statements::reset(owner.pool()).await?;
    let settled = settle(owner, limit).await;
    if let Some(out) = out {
        super::diagnostics::statements(owner, out, "settle-statements.tsv").await?;
    }
    settled?;
    ferrotask_testkit::statements::reset(owner.pool()).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::settled;

    #[test]
    fn three_quiet_windows_in_a_row_settle() {
        assert!(settled(&[11.0, 2.4, 1.8, 2.5], 2.5));
    }

    #[test]
    fn a_busy_window_among_the_last_three_does_not_settle() {
        assert!(!settled(&[1.0, 1.0, 3.0, 1.0, 1.0], 2.5));
        assert!(!settled(&[1.0, 1.0], 2.5), "two windows are too few");
    }
}
