// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's own position on the CDR's change feed and the effects of the
//! events up to it (`docs/architecture.md` sections 8.1, 8.5 and 9.3).
//!
//! [`apply`] takes a page of one feed domain in one transaction: it hands
//! each run of consecutive commits to the [`ChangeSink`], turns each `erase` event into an
//! erasure request journalled under the application key (or, while the
//! sink cannot be written, into an `erase_event_pending` row, which is no
//! control-plane change), and moves `feed_position` to the page's last
//! `seq` in the same transaction. In safe mode it moves no position: it
//! takes only the `erase` events, journalled once the journal replay is
//! complete and pending before, and records how far it scanned, so the
//! events of the lost window re-trigger the plans after the lift
//! (section 25.1, step 3). [`acknowledged`] records the `seq` the CDR's
//! cursor was moved to, never above the processed one; after a safe mode
//! nothing is acknowledged below the floor [`record_floor`] keeps, the
//! first `seq` above the CDR's cursor, so no acknowledgement falls below
//! that cursor. [`journal_pending`] journals the pending erasures in feed
//! order once the journal takes them. FerroTASK never treats the CDR's
//! cursor as its position. No specification governs this: our own design.

use std::future::Future;

use ferrotask_engine::change::{ChangeEvent, EventKind, FeedDomain};
use serde_json::value::RawValue;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::journal::{Appended, EntryType, JournalError, JournalSigner, SinkView, append};

use crate::journal::safe_mode::{replayed, safe_mode};
use crate::seal::LookupKeys;

/// The origin an erasure request from a feed event carries.
const ORIGIN: &str = "cdr_erase_event";

/// A feed step that failed; its transaction then commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FeedError {
    /// A statement failed.
    #[error("a change feed statement failed")]
    Store(#[from] sqlx::Error),
    /// The journal refused the erasure request.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The erasure request's entry could not be encoded or read.
    #[error("an erasure request entry could not be encoded or read")]
    Entry(#[source] serde_json::Error),
    /// The sink refused an event.
    #[error("the change sink refused an event")]
    Sink(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A page event names another domain, has no `seq`, or does not follow
    /// the position.
    #[error("a feed page event is out of order or of another domain")]
    OutOfOrder,
    /// An acknowledgement above the processed position or below the floor.
    #[error("an acknowledgement lies above the processed position or below the floor")]
    AboveProcessed,
    /// A `seq` past what the store holds.
    #[error("a feed seq is past what the store holds")]
    Seq,
}

/// Where FerroTASK stands on one feed domain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Position {
    /// The last `seq` whose effects are committed; `None` before the first
    /// page.
    pub processed: Option<u64>,
    /// The last `seq` the CDR's cursor was moved to.
    pub acknowledged: Option<u64>,
    /// The last `seq` a safe mode scanned for `erase` events.
    pub scanned: Option<u64>,
    /// The lowest `seq` an acknowledgement may name after a restore.
    pub ack_floor: Option<u64>,
    /// Whether the floor is still to be read.
    pub floor_pending: bool,
}

impl Position {
    /// Returns the `seq` the next read starts after: the processed position,
    /// or in safe mode the higher of it and the scanned one.
    #[must_use]
    pub fn read_after(self, safe_mode: bool) -> Option<u64> {
        if safe_mode {
            self.processed.max(self.scanned)
        } else {
            self.processed
        }
    }

    /// Returns whether `seq` may be acknowledged: processed, at or above
    /// the floor, and with no floor still to be read.
    #[must_use]
    pub fn acknowledges(self, seq: u64) -> bool {
        !self.floor_pending
            && self.processed.is_some_and(|processed| seq <= processed)
            && self.ack_floor.is_none_or(|floor| seq >= floor)
    }
}

/// What the commits of the feed reach: the watch index of section 9.3,
/// which re-evaluates the subscriptions an event can affect, inside the
/// transaction that moves the position.
pub trait ChangeSink: Sync {
    /// Applies `events`, consecutive commits of one page in page order,
    /// inside `tx`; delivery is at least once, so an event applied again has
    /// no further effect.
    fn apply(
        &self,
        tx: &mut PgConnection,
        events: &[ChangeEvent],
    ) -> impl Future<Output = Result<(), FeedError>> + Send;
}

/// The application journal an erasure request is committed under, and the
/// lookup keys an event's EHR id is found by.
#[derive(Clone, Copy)]
pub struct Erasures<'a> {
    /// The application journal key.
    pub signer: &'a dyn JournalSigner,
    /// What the replica last read of the sink.
    pub view: SinkView,
    /// Every retained lookup key.
    pub lookup: &'a LookupKeys,
}

impl std::fmt::Debug for Erasures<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Erasures")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

fn to_i64(seq: u64) -> Result<i64, FeedError> {
    i64::try_from(seq).map_err(|_past| FeedError::Seq)
}

fn to_u64(seq: Option<i64>) -> Result<Option<u64>, FeedError> {
    seq.map(|seq| u64::try_from(seq).map_err(|_negative| FeedError::Seq))
        .transpose()
}

/// Returns the position on `domain`.
///
/// # Errors
///
/// Returns [`FeedError::Store`] when the read fails.
pub async fn position(pool: &PgPool, domain: FeedDomain) -> Result<Position, FeedError> {
    type Row = (Option<i64>, Option<i64>, Option<i64>, Option<i64>, bool);
    let row: Option<Row> = sqlx::query_as(
        "SELECT processed_seq, acknowledged_seq, scanned_seq, ack_floor, floor_pending \
         FROM feed_position WHERE feed_domain = $1",
    )
    .bind(domain.as_str())
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        None => Position::default(),
        Some((processed, acknowledged, scanned, floor, floor_pending)) => Position {
            processed: to_u64(processed)?,
            acknowledged: to_u64(acknowledged)?,
            scanned: to_u64(scanned)?,
            ack_floor: to_u64(floor)?,
            floor_pending,
        },
    })
}

/// Returns whether the store is in safe mode, so the reader scans rather
/// than applies.
///
/// # Errors
///
/// Returns [`FeedError::Journal`] when the read fails.
pub async fn in_safe_mode(pool: &PgPool) -> Result<bool, FeedError> {
    let mut connection = pool.acquire().await?;
    Ok(safe_mode(&mut connection).await?.is_some())
}

/// The erasure request entry of a feed `erase` event.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct EventEntry {
    #[serde(rename = "type")]
    kind: String,
    key_id: Uuid,
    feed_domain: String,
    feed_seq: i64,
}

/// The random `subject_key` id of `ehr_id`, found by its index under every
/// retained lookup key; `None` for an EHR FerroTASK holds no key for.
async fn key_of(
    tx: &mut PgConnection,
    ehr_id: &str,
    lookup: &LookupKeys,
) -> Result<Option<Uuid>, FeedError> {
    Ok(
        sqlx::query_scalar("SELECT key_id FROM subject_key WHERE ehr_index = ANY($1)")
            .bind(lookup.indexes(ehr_id))
            .fetch_optional(&mut *tx)
            .await?,
    )
}

/// Journals the erasure request of `key_id` from the event at `seq` and
/// queues it, inside `tx`.
async fn request(
    tx: &mut Transaction<'_, Postgres>,
    erasures: Erasures<'_>,
    key_id: Uuid,
    domain: &str,
    seq: i64,
) -> Result<Appended, FeedError> {
    let entry = EventEntry {
        kind: EntryType::ErasureRequestFromEvent.name().to_owned(),
        key_id,
        feed_domain: domain.to_owned(),
        feed_seq: seq,
    };
    let raw = serde_json::value::to_raw_value(&entry).map_err(FeedError::Entry)?;
    let appended = append(tx, erasures.signer, &raw, erasures.view).await?;
    queue(tx, key_id, &appended).await?;
    Ok(appended)
}

async fn queue(tx: &mut PgConnection, key_id: Uuid, appended: &Appended) -> Result<(), FeedError> {
    sqlx::query("INSERT INTO erasure_request (key_id, origin, journal_entry) VALUES ($1, $2, $3)")
        .bind(key_id)
        .bind(ORIGIN)
        .bind(appended.entry_hash.as_slice())
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// Applies `events`, a page of `domain` in `seq` order after the position,
/// and moves the position to its last `seq`, in one transaction; returns
/// the new position.
///
/// Party events are taken without action. Each run of consecutive
/// clinical commits goes to `sink` as one call, in page order with the
/// `erase` events between the runs. An `erase` event for an EHR FerroTASK holds a key for becomes an
/// erasure request journalled under the application key while the journal
/// takes it, and an `erase_event_pending` row while it does not, so a sink
/// outage never holds the feed back; one for an EHR with no key queues
/// nothing, and one already pending is left to its pending row. In safe
/// mode the page is scanned instead: only its `erase` events are taken,
/// journalled once the journal replay is complete, the scanned position
/// moves and the processed one does not, and the floor is marked to be
/// read (`docs/architecture.md` sections 9.3 and 25.1).
///
/// # Errors
///
/// Returns [`FeedError::OutOfOrder`] for an event of another domain, with
/// no `seq` or not after the position, [`FeedError::Sink`] when the sink
/// refuses an event, [`FeedError::Journal`] when the journal refuses the
/// erasure request, and [`FeedError::Store`] when a statement fails;
/// nothing is then committed.
pub async fn apply(
    pool: &PgPool,
    domain: FeedDomain,
    events: &[ChangeEvent],
    sink: &impl ChangeSink,
    erasures: Erasures<'_>,
) -> Result<Position, FeedError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO feed_position (feed_domain) VALUES ($1) ON CONFLICT (feed_domain) DO NOTHING",
    )
    .bind(domain.as_str())
    .execute(&mut *tx)
    .await?;
    let (processed, scanned): (Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT processed_seq, scanned_seq FROM feed_position WHERE feed_domain = $1 FOR UPDATE",
    )
    .bind(domain.as_str())
    .fetch_one(&mut *tx)
    .await?;
    let mode = safe_mode(&mut tx).await?;
    let scanning = mode.is_some();
    // NOTE: docs/architecture.md sections 8.5 and 25.1: an erase event waits as a pending row while the journal takes no erasure entry.
    let journal_open = erasures.view.writable
        && match mode {
            None => true,
            Some(mode) => replayed(&mut tx, mode).await?,
        };
    let mut last = if scanning {
        processed.max(scanned)
    } else {
        processed
    };
    for event in events {
        let seq = to_i64(event.seq.ok_or(FeedError::OutOfOrder)?)?;
        if event.domain != domain || last.is_some_and(|p| seq <= p) {
            return Err(FeedError::OutOfOrder);
        }
        last = Some(seq);
    }
    for run in events.chunk_by(|one, next| one.kind == next.kind) {
        let kind = run.first().map(|event| event.kind);
        match (domain, kind) {
            (FeedDomain::Party, _) | (FeedDomain::Clinical, None) => {}
            (FeedDomain::Clinical, Some(EventKind::Commit)) if scanning => {}
            (FeedDomain::Clinical, Some(EventKind::Commit)) => sink.apply(&mut tx, run).await?,
            (FeedDomain::Clinical, Some(EventKind::Erase)) => {
                for event in run {
                    let seq = to_i64(event.seq.ok_or(FeedError::OutOfOrder)?)?;
                    erase(&mut tx, event, erasures, journal_open, domain.as_str(), seq).await?;
                }
            }
        }
    }
    let moved = if scanning {
        "UPDATE feed_position SET scanned_seq = $2, floor_pending = (ack_floor IS NULL) \
         WHERE feed_domain = $1"
    } else {
        "UPDATE feed_position SET processed_seq = $2, scanned_seq = NULL, \
         moved_at = clock_timestamp() WHERE feed_domain = $1"
    };
    if let Some(seq) = last {
        sqlx::query(moved)
            .bind(domain.as_str())
            .bind(seq)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    position(pool, domain).await
}

/// Takes the `erase` event at `seq`: journals its erasure request when
/// `journal_open`, pends it otherwise, and leaves one already pending.
async fn erase(
    tx: &mut Transaction<'_, Postgres>,
    event: &ChangeEvent,
    erasures: Erasures<'_>,
    journal_open: bool,
    domain: &str,
    seq: i64,
) -> Result<(), FeedError> {
    let key = match &event.ehr_id {
        Some(ehr) => key_of(tx, ehr.as_str(), erasures.lookup).await?,
        None => None,
    };
    let Some(key_id) = key else {
        return Ok(());
    };
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM erase_event_pending WHERE feed_domain = $1 AND feed_seq = $2)",
    )
    .bind(domain)
    .bind(seq)
    .fetch_one(&mut **tx)
    .await?;
    if pending {
        return Ok(());
    }
    if journal_open {
        request(tx, erasures, key_id, domain, seq).await?;
    } else {
        pend(tx, key_id, domain, seq).await?;
    }
    Ok(())
}

async fn pend(
    tx: &mut PgConnection,
    key_id: Uuid,
    domain: &str,
    seq: i64,
) -> Result<(), FeedError> {
    sqlx::query(
        "INSERT INTO erase_event_pending (feed_domain, feed_seq, key_id) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING",
    )
    .bind(domain)
    .bind(seq)
    .bind(key_id)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Moves the position on `domain` past events the CDR pruned.
///
/// The position moves to just below `oldest_seq`, and the instant it last
/// moved is returned, which the AQL reconciliation reads again from
/// (section 9.3); with no position or no retained event it moves nothing
/// and returns `None`.
///
/// # Errors
///
/// Returns [`FeedError::Store`] when a statement fails.
pub async fn skip_pruned(
    pool: &PgPool,
    domain: FeedDomain,
    oldest_seq: Option<u64>,
) -> Result<Option<jiff::Timestamp>, FeedError> {
    let moved: Option<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM moved_at) * 1000000)::bigint FROM feed_position \
         WHERE feed_domain = $1",
    )
    .bind(domain.as_str())
    .fetch_optional(pool)
    .await?;
    let (Some(moved), Some(oldest)) = (moved, oldest_seq) else {
        return Ok(None);
    };
    let below = to_i64(oldest)?.saturating_sub(1).max(0);
    sqlx::query(
        "UPDATE feed_position SET processed_seq = GREATEST(processed_seq, $2), \
         moved_at = clock_timestamp() WHERE feed_domain = $1",
    )
    .bind(domain.as_str())
    .bind(below)
    .execute(pool)
    .await?;
    jiff::Timestamp::from_microsecond(moved)
        .map(Some)
        .map_err(|_range| FeedError::Seq)
}

/// Records that the CDR's cursor on `domain` was moved to `seq`, which
/// clears the floor once it is reached.
///
/// # Errors
///
/// Returns [`FeedError::AboveProcessed`] for a `seq` above the processed
/// position, which the store's own check also refuses, or below the floor
/// or while it is still to be read, and [`FeedError::Store`] when the
/// write fails.
pub async fn acknowledged(pool: &PgPool, domain: FeedDomain, seq: u64) -> Result<(), FeedError> {
    let updated = sqlx::query(
        "UPDATE feed_position SET acknowledged_seq = $2, ack_floor = NULL \
         WHERE feed_domain = $1 AND processed_seq >= $2 AND NOT floor_pending \
           AND (ack_floor IS NULL OR $2 >= ack_floor)",
    )
    .bind(domain.as_str())
    .bind(to_i64(seq)?)
    .execute(pool)
    .await?;
    if updated.rows_affected() == 1 {
        Ok(())
    } else {
        Err(FeedError::AboveProcessed)
    }
}

/// Records `first`, the first `seq` a read after the CDR's cursor served,
/// as the floor of `domain`'s acknowledgements while one is to be read;
/// returns whether it was recorded.
///
/// # Errors
///
/// Returns [`FeedError::Store`] when the write fails.
pub async fn record_floor(
    pool: &PgPool,
    domain: FeedDomain,
    first: u64,
) -> Result<bool, FeedError> {
    let updated = sqlx::query(
        "UPDATE feed_position SET ack_floor = $2, floor_pending = false \
         WHERE feed_domain = $1 AND floor_pending",
    )
    .bind(domain.as_str())
    .bind(to_i64(first)?)
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

/// Journals each pending erasure in feed order, each with its request in
/// one transaction that deletes its pending row, and returns how many it
/// journalled; stops at the first the journal refuses.
///
/// # Errors
///
/// Returns [`FeedError::Journal`] when the journal refuses an entry, the
/// sink being unavailable again among them, and [`FeedError::Store`] when
/// a statement fails; the entries before it stay journalled. In safe mode
/// before the journal replay it journals nothing and returns 0.
pub async fn journal_pending(pool: &PgPool, erasures: Erasures<'_>) -> Result<usize, FeedError> {
    let pending: Vec<(String, i64, Uuid)> = sqlx::query_as(
        "SELECT feed_domain, feed_seq, key_id FROM erase_event_pending \
         ORDER BY feed_domain, feed_seq",
    )
    .fetch_all(pool)
    .await?;
    let mut journalled = 0;
    for (domain, seq, key_id) in pending {
        let mut tx = pool.begin().await?;
        match request(&mut tx, erasures, key_id, &domain, seq).await {
            Ok(_) => {}
            // NOTE: docs/architecture.md section 25.1 step 3; before the journal replay a pending erasure waits.
            Err(FeedError::Journal(JournalError::SafeMode)) => return Ok(journalled),
            Err(error) => return Err(error),
        }
        sqlx::query("DELETE FROM erase_event_pending WHERE feed_domain = $1 AND feed_seq = $2")
            .bind(&domain)
            .bind(seq)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        journalled += 1;
    }
    Ok(journalled)
}

/// Replays an erasure request entry from a feed event under its original
/// journal entry (`docs/architecture.md` section 25.1).
///
/// # Errors
///
/// Returns [`FeedError::Entry`] for an entry of another shape and
/// [`FeedError::Store`] when the insert fails.
pub(crate) async fn replay(
    tx: &mut PgConnection,
    entry: &RawValue,
    appended: &Appended,
) -> Result<(), FeedError> {
    let entry: EventEntry = serde_json::from_str(entry.get()).map_err(FeedError::Entry)?;
    queue(tx, entry.key_id, appended).await
}
