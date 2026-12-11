// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask journal resolve-fork` (`docs/architecture.md` sections 8.5
//! and 25.1), run by the signer role after a human review.
//!
//! The signed out-of-store sink is authoritative. In one transaction the
//! command marks the store's forked row and every later unpublished row
//! superseded under the fork record's sequence, signs the fork record
//! listing them, allocated above the sink's highest entry, writes the
//! `safe_mode` row whose replay window runs from the entry below the fork
//! point to the sink's highest, and moves `journal_head` to the sink's
//! highest. No process resolves a fork by itself. No specification governs
//! this: our own design.

use sqlx::PgPool;

use crate::journal::publish::{
    Against, Outcome, PublishError, Published, SegmentPolicy, against, publish,
};
use crate::journal::{
    EntryType, Frame, JournalError, JournalSigner, SigningRole, SinkHead, Slot, advance, hash32,
    head, write,
};
use crate::sink::Sink;

/// One row the fork record superseded.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Superseded {
    /// The row's sequence.
    pub seq: i64,
    /// The role whose key signed it.
    pub role: String,
    /// The entry type.
    #[serde(rename = "type")]
    pub kind: String,
    /// The entry hash, hexadecimal.
    pub entry_hash: String,
}

/// What `journal resolve-fork` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The fork record's sequence.
    pub fork_record: i64,
    /// The sequence of the forked row.
    pub fork_seq: i64,
    /// Every row it superseded, in sequence order.
    pub superseded: Vec<Superseded>,
    /// The publisher run after the commit.
    pub published: Published,
}

/// A resolution that failed; nothing was stored when the commit failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ForkError {
    /// The key is not the signer's journal key.
    #[error("journal resolve-fork signs under the signer journal key")]
    NotSigner,
    /// The store holds no row that forks from the sink.
    #[error("the store holds no row that forks from the sink")]
    NoFork,
    /// The sink holds no entry.
    #[error("the sink holds no entry")]
    EmptySink,
    /// The journal write failed.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The publisher run failed after the commit.
    #[error(transparent)]
    Publish(#[from] PublishError),
}

/// The fork record entry.
#[derive(serde::Serialize)]
struct ForkRecord<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    fork_seq: i64,
    sink_highest: i64,
    superseded: &'a [Superseded],
}

type Row = (i64, Option<Vec<u8>>, Vec<u8>, Vec<u8>, String);

/// Returns the sequence of the first unpublished row that forks from the
/// sink.
async fn fork_point(sink: &Sink, rows: &[Row]) -> Result<i64, ForkError> {
    for (seq, prev, entry_hash, _, _) in rows {
        let prev = prev.as_deref().map(hash32).transpose()?;
        let placed = against(sink, *seq, prev, hash32(entry_hash)?)
            .await
            .map_err(PublishError::from)?;
        if placed == Against::Fork {
            return Ok(*seq);
        }
    }
    Err(ForkError::NoFork)
}

/// Resolves the fork between `pool` and `sink` under `signer`, the signer
/// journal key, then publishes the fork record.
///
/// # Errors
///
/// Returns [`ForkError::NotSigner`] for another key, [`ForkError::NoFork`]
/// when every unpublished row chains to the sink, and [`ForkError::Journal`]
/// or [`ForkError::Publish`] when the store, the key or the sink refuses.
pub async fn resolve_fork(
    pool: &PgPool,
    sink: &Sink,
    signer: &dyn JournalSigner,
    policy: SegmentPolicy,
) -> Result<Resolved, ForkError> {
    if signer.role() != SigningRole::Signer {
        return Err(ForkError::NotSigner);
    }
    let highest = sink
        .highest_journal()
        .await
        .map_err(PublishError::from)?
        .map(|(seq, entry_hash)| SinkHead { seq, entry_hash })
        .ok_or(ForkError::EmptySink)?;
    let mut tx = pool.begin().await.map_err(JournalError::from)?;
    let current = head(&mut tx).await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT seq, prev_hash, entry_hash, entry, signing_role FROM journal_outbox \
         WHERE published_at IS NULL AND superseded_by IS NULL ORDER BY seq",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(JournalError::from)?;
    let fork_seq = fork_point(sink, &rows).await?;
    let superseded = rows
        .iter()
        .filter(|(seq, ..)| *seq >= fork_seq)
        .map(|(seq, _, entry_hash, entry, role)| {
            let frame: Frame<'_> = serde_json::from_slice(entry).map_err(JournalError::Frame)?;
            Ok(Superseded {
                seq: *seq,
                role: role.clone(),
                kind: EntryType::of(frame.entry)?.name().to_owned(),
                entry_hash: hex::encode(entry_hash),
            })
        })
        .collect::<Result<Vec<_>, JournalError>>()?;
    let slot = Slot {
        seq: highest.seq.checked_add(1).ok_or(JournalError::Exhausted)?,
        prev: Some(highest.entry_hash),
        advances: false,
    };
    sqlx::query(
        "UPDATE journal_outbox SET superseded_by = $1 \
         WHERE superseded_by IS NULL AND published_at IS NULL AND seq >= $2",
    )
    .bind(slot.seq)
    .bind(fork_seq)
    .execute(&mut *tx)
    .await
    .map_err(JournalError::from)?;
    for row in &superseded {
        tracing::warn!(
            seq = row.seq,
            role = row.role.as_str(),
            entry_type = row.kind.as_str(),
            fork_record = slot.seq,
            "journal row superseded by a fork record"
        );
    }
    let entry = serde_json::value::to_raw_value(&ForkRecord {
        kind: EntryType::ForkRecord.name(),
        fork_seq,
        sink_highest: highest.seq,
        superseded: &superseded,
    })
    .map_err(JournalError::Frame)?;
    let entry_hash = write(&mut tx, signer, &slot, current.current, &entry).await?;
    let window_store_seq = fork_seq.checked_sub(1).ok_or(JournalError::Exhausted)?;
    sqlx::query(
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq, \
         entered_by) VALUES ('entered', $1, $2, $3, $4, 'fork_record')",
    )
    .bind(slot.seq)
    .bind(entry_hash.as_slice())
    .bind(window_store_seq)
    .bind(highest.seq)
    .execute(&mut *tx)
    .await
    .map_err(JournalError::from)?;
    advance(&mut tx, highest.seq, &highest.entry_hash, current.current).await?;
    tx.commit().await.map_err(JournalError::from)?;
    let published = publish(pool, sink, policy).await?;
    if let Outcome::Fork { seq } = published.outcome {
        tracing::error!(seq, "the journal forks again after its resolution");
    }
    Ok(Resolved {
        fork_record: slot.seq,
        fork_seq,
        superseded,
        published,
    })
}
