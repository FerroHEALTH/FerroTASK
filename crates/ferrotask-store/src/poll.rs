// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's own position on the AQL poll over
//! `commit_audit/time_committed`, and the templates the poll reads
//! (`docs/architecture.md` sections 8.1 and 9.3).
//!
//! [`since`] is the commit instant the next poll reads from, set to the
//! database clock on the first poll, since the evaluations a deployment
//! starts read the data before it. [`apply`] hands a page's commits to the
//! [`ChangeSink`] and moves the instant to the page's latest in one
//! transaction; delivery is at least once, so the commits at that instant
//! come again. [`watched_templates`] is what the poller's token asks read
//! on: the templates the current deployments' artefacts compiled against.
//! [`slot`] takes one of the deployment's slots for an AQL query in flight,
//! so every replica's poll together keeps under the `cdr` setting's
//! `poll_in_flight` (section 25.6). No specification governs this: our own
//! design.

use std::collections::BTreeSet;

use ferrotask_engine::change::ChangeEvent;
use jiff::Timestamp;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use crate::clock;
use crate::feed::{ChangeSink, FeedError};

fn micros(instant: Timestamp) -> i64 {
    instant.as_microsecond()
}

fn instant(micros: i64) -> Result<Timestamp, FeedError> {
    Timestamp::from_microsecond(micros).map_err(|_range| FeedError::Seq)
}

async fn read(tx: &mut PgConnection, lock: bool) -> Result<Option<i64>, FeedError> {
    let statement = if lock {
        "SELECT (extract(epoch FROM since) * 1000000)::bigint FROM poll_position FOR UPDATE"
    } else {
        "SELECT (extract(epoch FROM since) * 1000000)::bigint FROM poll_position"
    };
    Ok(sqlx::query_scalar(statement)
        .fetch_optional(&mut *tx)
        .await?)
}

async fn write(tx: &mut PgConnection, since: i64) -> Result<(), FeedError> {
    sqlx::query(
        "INSERT INTO poll_position (since) \
         VALUES (timestamptz 'epoch' + $1 * interval '1 microsecond') \
         ON CONFLICT (only_row) DO UPDATE SET since = EXCLUDED.since, moved_at = clock_timestamp()",
    )
    .bind(since)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Returns the instant the next poll reads from, recording the database
/// clock on the first poll.
///
/// # Errors
///
/// Returns [`FeedError::Store`] when a statement fails.
pub async fn since(pool: &PgPool) -> Result<Timestamp, FeedError> {
    let mut tx = pool.begin().await?;
    let since = if let Some(since) = read(&mut tx, true).await? {
        instant(since)?
    } else {
        let now = clock::now(&mut *tx).await?;
        write(&mut tx, now.as_microsecond()).await?;
        now
    };
    tx.commit().await?;
    Ok(since)
}

/// Applies `events`, a poll page, through `sink`, and moves the position to
/// `latest` when it lies after it, in one transaction; returns the new
/// position.
///
/// # Errors
///
/// Returns [`FeedError::Sink`] when the sink refuses an event and
/// [`FeedError::Store`] when a statement fails; nothing is then committed.
pub async fn apply(
    pool: &PgPool,
    events: &[ChangeEvent],
    latest: Option<Timestamp>,
    sink: &impl ChangeSink,
) -> Result<Timestamp, FeedError> {
    let mut tx = pool.begin().await?;
    let mut since = read(&mut tx, true).await?.unwrap_or(i64::MIN);
    sink.apply(&mut tx, events).await?;
    if let Some(latest) = latest.map(micros)
        && latest > since
    {
        write(&mut tx, latest).await?;
        since = latest;
    }
    tx.commit().await?;
    instant(since)
}

/// Moves the position back to `to` when it lies after it, so the next poll
/// reads again from there: the reconciliation after the change feed lost
/// events (section 9.3).
///
/// # Errors
///
/// Returns [`FeedError::Store`] when a statement fails.
pub async fn rewind(pool: &PgPool, to: Timestamp) -> Result<(), FeedError> {
    let mut tx = pool.begin().await?;
    let to = micros(to);
    if read(&mut tx, true).await?.is_none_or(|since| since > to) {
        write(&mut tx, to).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Rewinds the position to the restore point of the newest restore epoch,
/// once per epoch, and returns that point when it rewound.
///
/// On a CDR without a positioned feed a restore cannot read the lost window
/// from the feed, so the AQL poll reads it again from the restore point
/// (`docs/architecture.md` section 25.1, "On a CDR without a positioned
/// feed"). The position never moves forward, and the epoch it was rewound
/// for is recorded, so a later call for the same epoch rewinds nothing.
///
/// # Errors
///
/// Returns [`FeedError::Store`] when a statement fails.
pub async fn rewind_for_restore(pool: &PgPool) -> Result<Option<Timestamp>, FeedError> {
    let mut tx = pool.begin().await?;
    let Some((epoch, point)) = newest_epoch(&mut tx).await? else {
        return Ok(None);
    };
    let held: Option<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT (extract(epoch FROM since) * 1000000)::bigint, rewound_epoch \
         FROM poll_position FOR UPDATE",
    )
    .fetch_optional(&mut *tx)
    .await?;
    if held.is_some_and(|(_, rewound)| rewound == Some(epoch)) {
        return Ok(None);
    }
    let since = held.map_or(point, |(since, _)| since.min(point));
    sqlx::query(
        "INSERT INTO poll_position (since, rewound_epoch) \
         VALUES (timestamptz 'epoch' + $1 * interval '1 microsecond', $2) \
         ON CONFLICT (only_row) DO UPDATE SET since = EXCLUDED.since, \
         rewound_epoch = EXCLUDED.rewound_epoch, moved_at = clock_timestamp()",
    )
    .bind(since)
    .bind(epoch)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    instant(point).map(Some)
}

/// Returns whether the poll still reads a restore's lost window: the
/// position was rewound for the newest restore epoch and lies before the
/// time of that restore.
///
/// # Errors
///
/// Returns [`FeedError::Store`] when the read fails.
pub async fn catching_up(pool: &PgPool) -> Result<bool, FeedError> {
    let pending: Option<bool> = sqlx::query_scalar(
        "SELECT p.since < e.restored_at FROM poll_position p \
         JOIN restore_epoch e ON e.epoch_id = p.rewound_epoch \
         WHERE e.epoch_id = (SELECT max(epoch_id) FROM restore_epoch WHERE record_kind = 'epoch')",
    )
    .fetch_optional(pool)
    .await?;
    Ok(pending.unwrap_or(false))
}

/// Returns the newest restore epoch's id and restore point, in
/// microseconds since the Unix epoch.
async fn newest_epoch(tx: &mut PgConnection) -> Result<Option<(i64, i64)>, FeedError> {
    Ok(sqlx::query_as(
        "SELECT epoch_id, (extract(epoch FROM restore_point) * 1000000)::bigint \
         FROM restore_epoch WHERE record_kind = 'epoch' ORDER BY epoch_id DESC LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await?)
}

/// Returns the templates the current deployments' artefacts compiled
/// against, the latest version of each deployment counting.
///
/// # Errors
///
/// Returns [`FeedError::Store`] when the read fails.
pub async fn watched_templates(pool: &PgPool) -> Result<BTreeSet<String>, FeedError> {
    let templates: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT t.template_id FROM \
         (SELECT DISTINCT ON (deployment_id) artefact_hash, withdrawn FROM deployment \
          ORDER BY deployment_id, version DESC) d \
         JOIN compiled_program p ON p.artefact_hash = d.artefact_hash \
         JOIN template t ON t.content_hash = ANY (p.template_hashes) \
         WHERE NOT d.withdrawn",
    )
    .fetch_all(pool)
    .await?;
    Ok(templates.into_iter().collect())
}

/// Returns the templates the service identity's calls read compositions of.
///
/// They are the [`watched_templates`], those of the artefact of each
/// execution that has not ended, whose deployment may have moved on, and
/// that of each held commit point, whose key a person's decision asks the
/// CDR for.
///
/// # Errors
///
/// Returns [`FeedError::Store`] when the read fails.
pub async fn read_templates(pool: &PgPool) -> Result<BTreeSet<String>, FeedError> {
    let running: Vec<String> = sqlx::query_scalar(
        "SELECT t.template_id FROM \
         (SELECT DISTINCT artefact_hash FROM work_plan_execution WHERE ended_at IS NULL) e \
         JOIN compiled_program p ON p.artefact_hash = e.artefact_hash \
         JOIN template t ON t.content_hash = ANY (p.template_hashes) \
         UNION SELECT template_id FROM commit_point WHERE commit_state = 'held'",
    )
    .fetch_all(pool)
    .await?;
    let mut templates = watched_templates(pool).await?;
    templates.extend(running);
    Ok(templates)
}

/// The class of the advisory locks that are the poll's query slots, one
/// lock per slot.
pub const POLL_SLOT_LOCK: i32 = 0x4654_504c;

/// One slot for an AQL query in flight, held until it is dropped.
///
/// The slot is a transaction-level advisory lock, so a slot whose holder
/// dies is released with its session.
pub struct Slot {
    held: Transaction<'static, Postgres>,
    index: i32,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot")
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

impl Slot {
    /// Returns the slot's index, below the bound it was taken under.
    #[must_use]
    pub fn index(&self) -> i32 {
        self.index
    }

    /// Gives the slot back.
    ///
    /// # Errors
    ///
    /// Returns [`FeedError::Store`] when the release fails; the slot is then
    /// released with its session.
    pub async fn release(self) -> Result<(), FeedError> {
        self.held.rollback().await?;
        Ok(())
    }
}

/// Takes a free slot of the `bound` slots every replica shares for an AQL
/// query in flight, or `None` when all are held.
///
/// The bound is read by the caller at each call, so a bound lowered at run
/// time applies to the next query; slots above it are never taken.
///
/// # Errors
///
/// Returns [`FeedError::Store`] when a statement fails.
pub async fn slot(pool: &PgPool, bound: u32) -> Result<Option<Slot>, FeedError> {
    let mut held = pool.begin().await?;
    for index in 0..i32::try_from(bound).unwrap_or(i32::MAX) {
        let taken: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1, $2)")
            .bind(POLL_SLOT_LOCK)
            .bind(index)
            .fetch_one(&mut *held)
            .await?;
        if taken {
            return Ok(Some(Slot { held, index }));
        }
    }
    held.rollback().await?;
    Ok(None)
}
