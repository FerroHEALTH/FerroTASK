// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The verify step of `docs/architecture.md` section 8.5: the history
//! chains, their signed anchors, the head checkpoints, the heads the sink
//! holds and its journal chain, checked against each other.
//!
//! Each remaining chain starts at the signed anchor whose range ends just
//! below its oldest row, or at its origin. A work plan execution's
//! `HISTORY_SEGMENT` records must cover its remaining rows contiguously,
//! each naming the one before it and holding at most 10,000 events, and
//! each clear event's `sequence` must be its row's (the PROC 2.0.0 draft's
//! rules H2 and H3). Each stored head, a checkpoint or a restore epoch
//! record, is checked in the order it was signed: its root is recomputed
//! from its stored leaves or lost instance ids, and its previous root
//! compared with the head before it, or, for an epoch, with the newest head
//! it supersedes. Each head the sink holds must verify, chain to the one
//! before it, and match a stored head, unless a restore epoch whose
//! signature verifies supersedes it: such a head verifies as published and
//! is no longer compared with the store. The leaves of every restore epoch
//! and of the newest published checkpoint must each still be in the store:
//! the row at the leaf's sequence with the leaf's chain hash, or a signed
//! anchor that covers it. A chain cut short from its newest end therefore
//! fails the leaf check, and any fork from a published checkpoint without
//! such an epoch is a finding. The sink's journal chain verifies from the
//! anchor that opens its oldest remaining segment, each entry under its
//! role's journal certificate, and the sink holds every entry the store
//! marks published. Every other signature must be one the
//! [`RecordVerifier`] accepts, an RFC 9980 algorithm ID 30 signature by a
//! configured anchor key. No specification governs this: our own design.

pub mod chains;
mod heads;
mod journal_chain;

use std::collections::BTreeMap;

use sqlx::PgPool;
use uuid::Uuid;

use crate::anchor::{AnchorError, StoredHead, stored_heads};
use crate::history::{self, HistoryError};
use crate::journal::replay::Keyring;
use crate::journal::segment::ChainError;
use crate::sink::record::HeadRecord;
use crate::sink::{Sink, SinkError};
use crate::verify::chains::{SegmentFault, anchors, check_chain, check_events, check_leaves};
use crate::verify::heads::{check_published, check_sink_chain, check_stored};

/// Checks a signature of the signer role's records.
pub trait RecordVerifier: Send + Sync {
    /// Returns whether `signature` is a valid signature over `frame` by the
    /// key whose v6 fingerprint is `key_id`; a key it does not hold, or a
    /// signature of another algorithm, is not valid.
    fn verifies(&self, key_id: &[u8], frame: &[u8], signature: &[u8]) -> bool;
}

/// A verify run that could not read what it checks.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum VerifyError {
    /// The store refused a read.
    #[error("the store refused a read of the verify step")]
    Store(#[from] sqlx::Error),
    /// The history could not be read.
    #[error("the history could not be read")]
    History(#[from] HistoryError),
    /// A stored checkpoint could not be read.
    #[error("a head checkpoint could not be read")]
    Checkpoint(#[from] AnchorError),
    /// The sink could not be read.
    #[error("the sink could not be read")]
    Sink(#[from] SinkError),
}

/// One thing the verify step found wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Finding {
    /// An anchor's signature does not verify, or names an algorithm this
    /// build does not accept.
    AnchorSignature {
        /// The anchor.
        anchor_id: i64,
    },
    /// A chain's oldest remaining row has no signed anchor ending just
    /// below it: rows were deleted without one.
    UnanchoredGap {
        /// The instance.
        instance_id: Uuid,
        /// The oldest remaining sequence number.
        oldest_seq: i64,
    },
    /// A chain does not verify: a gap, an altered row or an unknown hash
    /// algorithm.
    Chain {
        /// The instance.
        instance_id: Uuid,
        /// What the chain check found.
        reason: String,
    },
    /// A checkpoint's signature does not verify.
    CheckpointSignature {
        /// The checkpoint.
        checkpoint_id: i64,
    },
    /// A checkpoint's root is not the root of its leaves, or its leaf
    /// count is not their number.
    CheckpointLeaves {
        /// The checkpoint.
        checkpoint_id: i64,
    },
    /// A checkpoint's previous root is not the root of the checkpoint
    /// before it.
    CheckpointPrevious {
        /// The checkpoint.
        checkpoint_id: i64,
    },
    /// A head the sink holds does not verify.
    PublishedSignature {
        /// Its root, lower-case hexadecimal.
        root: String,
    },
    /// A head the sink holds matches no stored checkpoint.
    PublishedUnknown {
        /// Its root, lower-case hexadecimal.
        root: String,
    },
    /// A checkpoint marked published is not in the sink.
    PublishedMissing {
        /// The checkpoint.
        checkpoint_id: i64,
    },
    /// A head the sink holds does not name the head before it as its
    /// previous.
    PublishedPrevious {
        /// Its root, lower-case hexadecimal.
        root: String,
    },
    /// A restore epoch or lost-instance record's signature does not verify.
    EpochSignature {
        /// The record.
        epoch_id: i64,
    },
    /// A restore epoch's root is not the root of its restored heads, or a
    /// lost-instance record's not the root of its sorted instance ids.
    EpochRoot {
        /// The record.
        epoch_id: i64,
    },
    /// A restore epoch does not chain to the newest head it supersedes, or
    /// a lost-instance record to the head before it.
    EpochPrevious {
        /// The record.
        epoch_id: i64,
    },
    /// A restore record marked published is not in the sink.
    EpochMissing {
        /// The record.
        epoch_id: i64,
    },
    /// A leaf of the newest published head is no longer in the store: the
    /// chain was cut short from its newest end.
    LeafMissing {
        /// The instance.
        instance_id: String,
        /// The leaf's sequence number.
        seq: i64,
    },
    /// The row at a leaf's sequence has another chain hash.
    LeafChanged {
        /// The instance.
        instance_id: String,
        /// The leaf's sequence number.
        seq: i64,
    },
    /// A work plan execution's segments do not cover its remaining rows
    /// as the PROC 2.0.0 draft's rule H3 asks.
    Segments {
        /// The instance.
        instance_id: Uuid,
        /// What the segment check found.
        fault: SegmentFault,
    },
    /// A clear event's body is no event of its kind, or its `sequence` is
    /// not its row's (rule H2).
    Event {
        /// The instance.
        instance_id: Uuid,
        /// The row's sequence number.
        seq: i64,
    },
    /// The sink holds lines that are no record.
    TornLines {
        /// How many.
        count: usize,
    },
    /// The sink's journal chain does not verify from the anchor that opens
    /// its oldest remaining segment: a segment missing out of order, a
    /// remaining chain with no covering anchor, or an entry that does not
    /// verify.
    Journal(ChainError),
    /// The store marks an entry published that the sink does not hold: the
    /// sink lost its newest entries.
    JournalTruncated {
        /// The newest sequence the store marks published.
        published: i64,
        /// The newest sequence the sink holds, `None` for none.
        sink_last: Option<i64>,
    },
}

/// What a verify run checked and found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// The anchors checked.
    pub anchors: usize,
    /// The chains checked.
    pub chains: usize,
    /// The checkpoints checked.
    pub checkpoints: usize,
    /// The restore epoch records checked.
    pub epochs: usize,
    /// The published heads checked.
    pub published: usize,
    /// The published heads a verified restore epoch supersedes, which are
    /// not compared with the store.
    pub superseded: usize,
    /// The journal entries the sink holds, checked.
    pub journal: usize,
    /// Everything found wrong, empty when all verifies.
    pub findings: Vec<Finding>,
}

impl Report {
    /// Returns whether everything verified.
    #[must_use]
    pub fn verified(&self) -> bool {
        self.findings.is_empty()
    }
}

/// Runs the verify step over the store at `pool` and the sink, with the
/// anchor signatures checked by `verifier` and the journal entries under
/// `journal_keys`.
///
/// # Errors
///
/// Returns [`VerifyError`] when the store or the sink cannot be read; what
/// does not verify is a [`Finding`] of the report, never an error.
pub async fn verify(
    pool: &PgPool,
    sink: &Sink,
    verifier: &dyn RecordVerifier,
    journal_keys: &Keyring,
) -> Result<Report, VerifyError> {
    let mut report = Report::default();
    let anchors = anchors(pool, verifier).await?;
    report.anchors = anchors.len();
    for anchor in anchors.iter().filter(|anchor| !anchor.valid) {
        report.findings.push(Finding::AnchorSignature {
            anchor_id: anchor.anchor_id,
        });
    }
    let instances: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT instance_id FROM history ORDER BY instance_id")
            .fetch_all(pool)
            .await?;
    let mut remaining: BTreeMap<Uuid, Vec<history::Row>> = BTreeMap::new();
    for instance_id in instances {
        let rows = history::rows(pool, instance_id).await?;
        report.chains += 1;
        check_chain(instance_id, &rows, &anchors, &mut report.findings);
        let segments = history::segments(pool, instance_id).await?;
        check_events(instance_id, &rows, &segments, &mut report.findings);
        remaining.insert(instance_id, rows);
    }
    let mut connection = pool.acquire().await?;
    let stored = stored_heads(&mut connection).await?;
    drop(connection);
    report.checkpoints = stored
        .iter()
        .filter(|head| matches!(head, StoredHead::Checkpoint(_)))
        .count();
    report.epochs = stored.len().saturating_sub(report.checkpoints);
    let superseded = check_stored(&stored, verifier, &mut report.findings);
    for head in &stored {
        if let StoredHead::Epoch(epoch) = head
            && epoch.is_epoch()
        {
            check_leaves(&epoch.leaves, &remaining, &anchors, &mut report.findings);
        }
    }
    let records = sink.records().await?;
    if !records.torn.is_empty() {
        report.findings.push(Finding::TornLines {
            count: records.torn.len(),
        });
    }
    let heads: Vec<&HeadRecord> = records.heads().collect();
    report.published = heads.len();
    check_sink_chain(&heads, &mut report.findings);
    let published = check_published(&heads, &stored, &superseded, verifier, &mut report.findings);
    report.superseded = published.superseded;
    if let Some(StoredHead::Checkpoint(newest)) = published.newest {
        check_leaves(&newest.leaves, &remaining, &anchors, &mut report.findings);
    }
    report.journal =
        journal_chain::check(pool, &records.records, journal_keys, &mut report.findings).await?;
    Ok(report)
}
