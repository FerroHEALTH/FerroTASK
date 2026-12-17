// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The arm's wait for the work the server starts with to drain before the
//! gate's idle phase.
//!
//! The seeded notes are committed before the server starts, so its change
//! lane reads them from the feed once it serves. The arm counts the
//! database's transactions, `xact_commit` plus `xact_rollback` as the gate
//! does, and returns once the rate is at most the plan's idle limit over
//! consecutive windows of [`WINDOW`] that together span the longest lane
//! interval of the server, and at least [`QUIET_WINDOWS`] of them: a lane
//! whose next pass is due later than a shorter quiet run would still land
//! in the gate's idle phase. The intervals are read from the settings the
//! server runs with. A server that never settles fails the arm after
//! [`BOUND`]. What ran while it settled is written to
//! `settle-statements.tsv` beside the run's own statements. No
//! specification governs the arm: our own design.

use std::path::Path;
use std::time::Duration;

use ferrotask_server::settings::snapshot::SettingsCache;
use ferrotask_store::store::Store;

use super::ArmError;

/// One measured window.
const WINDOW: Duration = Duration::from_secs(10);

/// The fewest consecutive quiet windows that settle the arm.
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

/// The longest interval of a lane of the server that writes the database
/// of `owner`, as its settings stand: the change lane's poll, the journal
/// lane's publication, and the rest of a lane with nothing due.
///
/// # Errors
///
/// Returns [`ArmError::SettingsUnread`] when the settings cannot be read.
async fn longest_lane_interval(owner: &Store) -> Result<Duration, ArmError> {
    let cache = SettingsCache::new(owner.clone());
    cache.refresh().await;
    let snapshot = cache.current()?;
    let groups = snapshot.groups();
    let seconds = groups
        .cdr
        .poll_interval_seconds
        .max(groups.journal.publish_interval_seconds);
    Ok(Duration::from_secs(u64::from(seconds)).max(ferrotask_server::wake::REST))
}

/// The consecutive quiet windows that span `longest`, and at least
/// [`QUIET_WINDOWS`].
fn quiet_windows(longest: Duration) -> usize {
    let spanning = longest.as_millis().div_ceil(WINDOW.as_millis());
    usize::try_from(spanning)
        .unwrap_or(usize::MAX)
        .max(usize::try_from(QUIET_WINDOWS).unwrap_or(usize::MAX))
}

/// Whether `windows` ends in `quiet` rates of at most `limit`.
fn settled(windows: &[f64], limit: f64, quiet: usize) -> bool {
    windows.len() >= quiet && windows.iter().rev().take(quiet).all(|rate| *rate <= limit)
}

/// Waits until the database of `owner` runs at most `limit` transactions a
/// second over `quiet` consecutive windows.
///
/// # Errors
///
/// Returns [`ArmError::NotSettled`] with the last rate when it does not
/// within [`BOUND`], and [`ArmError::Sql`] when a count fails.
async fn settle(owner: &Store, limit: f64, quiet: usize) -> Result<(), ArmError> {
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
        if settled(&rates, limit, quiet) {
            return Ok(());
        }
    }
    Err(ArmError::NotSettled {
        rate: rates.last().copied().unwrap_or(f64::NAN),
        limit,
    })
}

/// Waits for the database of `owner` to settle under `limit` over the
/// longest lane interval of the server, writes the statements that ran
/// meanwhile to `settle-statements.tsv` in `out`, and starts the run's
/// statement count afresh.
///
/// # Errors
///
/// As [`settle`] and [`longest_lane_interval`], and
/// [`ArmError::Statements`] or [`ArmError::Io`] when the statements cannot
/// be counted or written.
pub(super) async fn quiet(owner: &Store, limit: f64, out: Option<&Path>) -> Result<(), ArmError> {
    let quiet = quiet_windows(longest_lane_interval(owner).await?);
    ferrotask_testkit::statements::reset(owner.pool()).await?;
    let settled = settle(owner, limit, quiet).await;
    if let Some(out) = out {
        super::diagnostics::statements(owner, out, "settle-statements.tsv").await?;
    }
    settled?;
    ferrotask_testkit::statements::reset(owner.pool()).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{BOUND, WINDOW, quiet_windows, settled};

    #[test]
    fn the_quiet_windows_span_the_longest_lane_interval() {
        assert_eq!(6, quiet_windows(Duration::from_secs(60)));
        assert_eq!(7, quiet_windows(Duration::from_secs(61)));
    }

    #[test]
    fn a_short_lane_interval_still_takes_three_quiet_windows() {
        assert_eq!(3, quiet_windows(Duration::from_secs(2)));
        assert_eq!(3, quiet_windows(Duration::ZERO));
    }

    #[test]
    fn the_default_lane_intervals_settle_well_within_the_bound() {
        let quiet = u32::try_from(quiet_windows(Duration::from_secs(60))).unwrap();
        assert!(WINDOW * quiet < BOUND);
    }

    #[test]
    fn as_many_quiet_windows_in_a_row_as_the_span_takes_settle() {
        assert!(settled(&[11.0, 2.4, 1.8, 2.5], 2.5, 3));
        assert!(settled(&[9.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0], 2.5, 6));
    }

    #[test]
    fn a_busy_window_among_the_last_ones_does_not_settle() {
        assert!(!settled(&[1.0, 1.0, 3.0, 1.0, 1.0], 2.5, 3));
        assert!(!settled(&[1.0, 1.0], 2.5, 3), "two windows are too few");
        assert!(
            !settled(&[1.0, 1.0, 1.0, 1.0, 1.0], 2.5, 6),
            "five quiet windows do not span a sixty-second lane"
        );
        assert!(!settled(&[1.0, 3.0, 1.0, 1.0, 1.0, 1.0, 1.0], 2.5, 6));
    }
}
