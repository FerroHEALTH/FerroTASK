// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What wakes a lane at rest.
//!
//! Each lane listens on a channel the rows that give it work notify
//! (migration `0010_lane_wake`). A lane runs, reads [`Next`],
//! and sleeps until then or until its channel is notified, at most a
//! minute. No specification governs this: our own design.

use jiff::Timestamp;
use sqlx::PgPool;

/// The commit lane's channel: a commit point that waits, retimed or
/// released, a halt and safe mode.
pub const COMMIT: &str = "ferrotask_commit";

/// The recovery lane's channel: safe mode and a restore epoch.
pub const RECOVERY: &str = "ferrotask_recovery";

/// The dispatch lane's channel: a dispatch mark made or re-armed, a
/// cancellation owed, a halt, safe mode, a runtime setting and an
/// execution leaving suspension.
pub const DISPATCH: &str = "ferrotask_dispatch";

/// The subscription delivery lane's channel: a history row, a
/// subscription, an execution and a delivery retimed.
pub const DELIVERY: &str = "ferrotask_delivery";

/// The journal publisher's channel: an outbox entry written, by any
/// replica or job.
pub const JOURNAL: &str = "ferrotask_journal";

/// When a lane's next work falls due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Next {
    /// The earliest instant its waiting work falls due; `None` when none
    /// waits.
    pub at: Option<Timestamp>,
    /// The database clock when it was read.
    pub now: Timestamp,
}

/// A read of [`Next`] that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NextError {
    /// The statement failed.
    #[error("a lane's next due instant could not be read")]
    Store(#[from] sqlx::Error),
    /// A stored instant is out of range.
    #[error("a stored instant is out of range")]
    Instant(#[source] jiff::Error),
}

/// When the commit lane next attempts a point: the earliest retry of a
/// point that waits, past the lease that holds it.
///
/// # Errors
///
/// Returns [`NextError`] when the read fails.
pub async fn commit(pool: &PgPool) -> Result<Next, NextError> {
    next(
        pool,
        "SELECT min(greatest(next_attempt_at, coalesce(claimed_until, next_attempt_at))) \
         FROM commit_point WHERE commit_state IN ('intent', 'commit pending')",
    )
    .await
}

/// When the dispatch lane next delivers an owed cancellation.
///
/// # Errors
///
/// Returns [`NextError`] when the read fails.
pub async fn cancellation(pool: &PgPool) -> Result<Next, NextError> {
    next(
        pool,
        "SELECT min(cancel_next_at) FROM dispatch WHERE cancel_state = 'owed'",
    )
    .await
}

/// When the delivery lane next posts to a live subscription with events
/// it has not delivered.
///
/// # Errors
///
/// Returns [`NextError`] when the read fails.
pub async fn delivery(pool: &PgPool) -> Result<Next, NextError> {
    next(
        pool,
        "SELECT min(d.next_attempt_at) FROM event_delivery d \
         JOIN event_subscription s ON s.subscription_id = d.subscription_id \
         WHERE s.ended_at IS NULL AND EXISTS (SELECT 1 FROM history h \
           WHERE h.instance_id = d.execution_id AND h.seq > d.delivered_seq)",
    )
    .await
}

/// Reads the instant `earliest` selects beside the database clock.
async fn next(pool: &PgPool, earliest: &'static str) -> Result<Next, NextError> {
    let (at, now): (Option<i64>, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT (extract(epoch FROM ({earliest})) * 1000000)::bigint, \
         (extract(epoch FROM clock_timestamp()) * 1000000)::bigint"
    )))
    .fetch_one(pool)
    .await?;
    let instant = |micros| Timestamp::from_microsecond(micros).map_err(NextError::Instant);
    Ok(Next {
        at: at.map(instant).transpose()?,
        now: instant(now)?,
    })
}
