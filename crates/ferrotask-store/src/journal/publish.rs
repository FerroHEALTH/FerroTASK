// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The publisher of `docs/architecture.md` section 8.5: the committed
//! outbox rows appended to the out-of-store sink in sequence order, under
//! the sink lock, so one process appends at a time.
//!
//! Each row is compared with the sink entry at its own sequence. No entry:
//! the row is appended once the entry one below has the hash the row names
//! as its previous. The same entry: an earlier publish ended before its
//! mark, so the row is marked and nothing is appended. A different entry,
//! or a previous hash the sink does not hold: a fork, and the publisher
//! stops at that row. A segment anchor opens a new sink segment. No
//! specification governs this: our own design.

use sqlx::PgPool;

use crate::clock;
use crate::journal::{EntryType, Frame, JournalError, SinkHead, hash32};
use crate::signed_time::{NotSignedTime, SignedTime};
use crate::sink::record::{JournalRecord, Record, SegmentRecord};
use crate::sink::{SINK_LOCK, Sink, SinkError};

/// How a segment the publisher opens is kept: the segment interval and the
/// sink's retention period (sections 8.5 and 25.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentPolicy {
    /// The segment interval, in calendar months.
    pub interval_months: u32,
    /// The retention period, in days.
    pub period_days: u32,
}

impl SegmentPolicy {
    /// Returns the retain-until date of a segment opened at `opened_at`:
    /// its opening plus one interval plus the period, so every entry in it
    /// is kept at least the period.
    ///
    /// # Errors
    ///
    /// Returns [`PublishError::Date`] when the date is out of range.
    pub fn retain_until(self, opened_at: SignedTime) -> Result<SignedTime, PublishError> {
        let span = jiff::Span::new()
            .try_months(i64::from(self.interval_months))
            .and_then(|span| span.try_days(i64::from(self.period_days)))
            .map_err(PublishError::Date)?;
        let utc = jiff::tz::Offset::UTC;
        let until = utc
            .to_datetime(opened_at.timestamp())
            .checked_add(span)
            .and_then(|datetime| utc.to_timestamp(datetime))
            .map_err(PublishError::Date)?;
        Ok(SignedTime::try_from(until)?)
    }
}

/// A publisher run that failed; the rows marked before it stay marked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PublishError {
    /// A store statement failed.
    #[error("a publisher statement failed")]
    Store(#[from] sqlx::Error),
    /// The sink refused a read or an append.
    #[error("the sink refused the publisher")]
    Sink(#[from] SinkError),
    /// A stored row does not read.
    #[error("a stored journal row does not read")]
    Journal(#[from] JournalError),
    /// A segment date is out of range.
    #[error("a segment date is out of range")]
    Date(#[source] jiff::Error),
    /// A segment time is not in the one form of a signed time.
    #[error("a segment time is not in the one form of a signed time")]
    Time(#[from] NotSignedTime),
}

/// How a publisher run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Every unpublished row is in the sink.
    Clean,
    /// The row at this sequence forks from the sink; nothing above it was
    /// published.
    Fork {
        /// The forked row's sequence.
        seq: i64,
    },
}

/// What a publisher run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    /// The sequences appended to the sink.
    pub appended: Vec<i64>,
    /// The sequences the sink already held, marked with no append.
    pub marked: Vec<i64>,
    /// How the run ended.
    pub outcome: Outcome,
    /// The sink's highest entry after the run.
    pub highest: Option<SinkHead>,
}

type Row = (
    i64,
    Option<Vec<u8>>,
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
    String,
    String,
);

/// The fields of a segment anchor the publisher reads.
#[derive(serde::Deserialize)]
struct Anchor {
    opened_at: SignedTime,
    retain_until: SignedTime,
}

/// Runs one publisher pass over `pool` into `sink`, opening a first
/// segment under `policy` when the sink has none.
///
/// # Errors
///
/// Returns [`PublishError`] when the store or the sink refuses; a command
/// whose append fails after its commit names its unpublished row, which
/// the next run appends.
pub async fn publish(
    pool: &PgPool,
    sink: &Sink,
    policy: SegmentPolicy,
) -> Result<Published, PublishError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SINK_LOCK)
        .execute(&mut *tx)
        .await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT seq, prev_hash, entry, signature, entry_hash, key_id, signature_algorithm, \
         hash_algorithm FROM journal_outbox \
         WHERE published_at IS NULL AND superseded_by IS NULL ORDER BY seq",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut appended = Vec::new();
    let mut marked = Vec::new();
    let mut outcome = Outcome::Clean;
    let mut failure = None;
    for (seq, prev, entry, signature, entry_hash, key_id, signature_algorithm, hash_algorithm) in
        rows
    {
        let record = JournalRecord {
            seq,
            prev_hash: prev.as_deref().map(hash32).transpose()?,
            entry_hash: hash32(&entry_hash)?,
            entry,
            signature,
            key_id: hash32(&key_id)?,
            signature_algorithm,
            hash_algorithm,
        };
        match place(sink, &record, policy, &mut tx).await {
            Ok(Placed::Appended) => appended.push(seq),
            Ok(Placed::Held) => marked.push(seq),
            Ok(Placed::Fork) => {
                outcome = Outcome::Fork { seq };
                break;
            }
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
        sqlx::query(
            "UPDATE journal_outbox SET published_at = clock_timestamp() \
             WHERE seq = $1 AND superseded_by IS NULL",
        )
        .bind(seq)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    if let Some(error) = failure {
        return Err(error);
    }
    let highest = sink
        .highest_journal()
        .await?
        .map(|(seq, entry_hash)| SinkHead { seq, entry_hash });
    Ok(Published {
        appended,
        marked,
        outcome,
        highest,
    })
}

/// Where one row went.
enum Placed {
    Appended,
    Held,
    Fork,
}

/// How a store row stands against the sink at its sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Against {
    /// The sink holds the same entry there.
    Held,
    /// The sink holds no entry there, and the entry below chains to it.
    Absent,
    /// The sink holds another entry there, or the entry below does not
    /// chain to it.
    Fork,
}

/// Compares the row at `seq` naming `prev` and hashing to `entry_hash` with
/// the sink.
pub(crate) async fn against(
    sink: &Sink,
    seq: i64,
    prev: Option<[u8; 32]>,
    entry_hash: [u8; 32],
) -> Result<Against, SinkError> {
    if let Some(held) = sink.journal_at(seq).await? {
        return Ok(if held.entry_hash == entry_hash {
            Against::Held
        } else {
            Against::Fork
        });
    }
    let below = match seq.checked_sub(1) {
        Some(0) | None => None,
        Some(below) => sink.journal_at(below).await?.map(|held| held.entry_hash),
    };
    Ok(if below == prev {
        Against::Absent
    } else {
        Against::Fork
    })
}

/// Compares `record` with the sink at its sequence and appends it when the
/// sink has no entry there and the entry below chains to it.
async fn place(
    sink: &Sink,
    record: &JournalRecord,
    policy: SegmentPolicy,
    tx: &mut sqlx::PgConnection,
) -> Result<Placed, PublishError> {
    match against(sink, record.seq, record.prev_hash, record.entry_hash).await? {
        Against::Held => return Ok(Placed::Held),
        Against::Fork => return Ok(Placed::Fork),
        Against::Absent => {}
    }
    put(sink, record, policy, tx).await?;
    Ok(Placed::Appended)
}

/// Appends `record` to the sink, opening the segment a segment anchor names
/// and a first segment when the sink has none.
pub(crate) async fn put(
    sink: &Sink,
    record: &JournalRecord,
    policy: SegmentPolicy,
    tx: &mut sqlx::PgConnection,
) -> Result<(), PublishError> {
    let frame: Frame<'_> = serde_json::from_slice(&record.entry)
        .map_err(|error| PublishError::Journal(JournalError::Frame(error)))?;
    if EntryType::of(frame.entry)? == EntryType::SegmentAnchor {
        let anchor: Anchor = serde_json::from_str(frame.entry.get())
            .map_err(|error| PublishError::Journal(JournalError::Frame(error)))?;
        sink.open_segment(SegmentRecord {
            opened_at: anchor.opened_at,
            retain_until: anchor.retain_until,
        })
        .await?;
    } else if sink.segments().await?.is_empty() {
        let opened_at = SignedTime::try_from(clock::now(&mut *tx).await?)?;
        sink.open_segment(SegmentRecord {
            opened_at,
            retain_until: policy.retain_until(opened_at)?,
        })
        .await?;
    }
    sink.append(&Record::Journal(record.clone())).await?;
    Ok(())
}
