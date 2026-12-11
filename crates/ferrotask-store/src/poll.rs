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
//! No specification governs this: our own design.

use std::collections::BTreeSet;

use ferrotask_engine::change::ChangeEvent;
use jiff::Timestamp;
use sqlx::{PgConnection, PgPool};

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
        since
    } else {
        let now: i64 =
            sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
                .fetch_one(&mut *tx)
                .await?;
        write(&mut tx, now).await?;
        now
    };
    tx.commit().await?;
    instant(since)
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
    for event in events {
        sink.apply(&mut tx, event).await?;
    }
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

/// Returns the templates the current deployments' artefacts compiled
/// against, the latest version of each deployment counting.
///
/// # Errors
///
/// Returns [`FeedError::Store`] when the read fails.
pub async fn watched_templates(pool: &PgPool) -> Result<BTreeSet<String>, FeedError> {
    let templates: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT t.template_id FROM \
         (SELECT DISTINCT ON (deployment_id) artefact_hash FROM deployment \
          ORDER BY deployment_id, version DESC) d \
         JOIN compiled_program p ON p.artefact_hash = d.artefact_hash \
         JOIN template t ON t.content_hash = ANY (p.template_hashes)",
    )
    .fetch_all(pool)
    .await?;
    Ok(templates.into_iter().collect())
}
