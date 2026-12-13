// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The verify step of `docs/architecture.md` section 8.5: the history
//! chains, their signed anchors, the head checkpoints and the heads the
//! sink holds, checked against each other.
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
//! such an epoch is a finding. Every signature must be one the
//! [`RecordVerifier`] accepts, an RFC 9980 algorithm ID 30 signature by a
//! configured anchor key. No specification governs this: our own design.

use std::collections::BTreeMap;

use openehr_proc::draft::proc_2_0::history::history_segment::HistorySegment;
use sqlx::PgPool;
use uuid::Uuid;

use crate::anchor::{
    AnchorError, AnchorFrame, CheckpointFrame, HASH_ALGORITHM, Leaf, SIGNATURE_ALGORITHM,
    StoredCheckpoint, StoredHead, leaves_root, stored_heads,
};
use crate::chain::{self, Start};
use crate::history::{self, HistoryError};
use crate::merkle;
use crate::restore::{RestoreFrame, StoredEpoch, instances_root};
use crate::sink::record::{HeadKind, HeadRecord};
use crate::sink::{Sink, SinkError};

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
}

/// How a work plan execution's segments fail rule H3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SegmentFault {
    /// No segment starts at the oldest remaining row.
    #[error("no segment starts at the oldest remaining row")]
    Start,
    /// A segment does not start right after the one before it, or does not
    /// name it.
    #[error("the segment at {first_sequence} does not follow the one before it")]
    Link {
        /// The segment's first sequence number.
        first_sequence: i64,
    },
    /// A segment holds more than 10,000 events.
    #[error("the segment at {first_sequence} holds more than 10,000 events")]
    Size {
        /// The segment's first sequence number.
        first_sequence: i64,
    },
    /// A segment other than the newest is open.
    #[error("the segment at {first_sequence} is open and not the newest")]
    Open {
        /// The segment's first sequence number.
        first_sequence: i64,
    },
    /// The newest segment does not end at the chain's head.
    #[error("the newest segment does not end at the head")]
    Head,
}

/// Checks `segments`, in sequence order, against a chain whose remaining
/// rows run from `oldest` to `head`.
///
/// # Errors
///
/// Returns the first [`SegmentFault`] found.
pub fn check_segments(
    segments: &[HistorySegment],
    oldest: i64,
    head: i64,
) -> Result<(), SegmentFault> {
    let first = segments
        .iter()
        .position(|segment| segment.first_sequence == oldest)
        .ok_or(SegmentFault::Start)?;
    let kept = segments.get(first..).unwrap_or_default();
    let mut previous: Option<&HistorySegment> = None;
    for segment in kept {
        let first_sequence = segment.first_sequence;
        if let Some(before) = previous {
            let follows = before.last_sequence.and_then(|last| last.checked_add(1))
                == Some(first_sequence)
                && segment.previous_segment.as_ref() == Some(&before.uid);
            if !follows {
                return Err(SegmentFault::Link { first_sequence });
            }
        }
        let end = segment.last_sequence.unwrap_or(head);
        if end
            .checked_sub(first_sequence)
            .is_none_or(|span| span >= history::SEGMENT_EVENTS)
        {
            return Err(SegmentFault::Size { first_sequence });
        }
        previous = Some(segment);
    }
    let Some(newest) = previous else {
        return Err(SegmentFault::Start);
    };
    if let Some(open) = kept
        .iter()
        .find(|segment| segment.last_sequence.is_none() && segment.uid != newest.uid)
    {
        return Err(SegmentFault::Open {
            first_sequence: open.first_sequence,
        });
    }
    if newest.last_sequence.is_some_and(|last| last != head) {
        return Err(SegmentFault::Head);
    }
    Ok(())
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

/// A stored anchor, with the frame its signature covers.
struct StoredAnchor {
    anchor_id: i64,
    instance_id: Uuid,
    first_seq: i64,
    last_seq: i64,
    head_hash: [u8; 32],
    valid: bool,
}

/// The columns of a stored anchor.
type AnchorRow = (
    i64,
    Uuid,
    i64,
    i64,
    Vec<u8>,
    i64,
    String,
    Vec<u8>,
    Vec<u8>,
    String,
);

/// Reads every anchor and checks its signature.
async fn anchors(
    pool: &PgPool,
    verifier: &dyn RecordVerifier,
) -> Result<Vec<StoredAnchor>, VerifyError> {
    let rows: Vec<AnchorRow> = sqlx::query_as(
        "SELECT anchor_id, instance_id, first_seq, last_seq, head_hash, \
         (extract(epoch FROM anchored_at) * 1000000)::bigint, hash_algorithm, key_id, signature, \
         signature_algorithm FROM history_anchor ORDER BY anchor_id",
    )
    .fetch_all(pool)
    .await?;
    let mut anchors = Vec::with_capacity(rows.len());
    for (
        anchor_id,
        instance_id,
        first_seq,
        last_seq,
        head_hash,
        anchored_at,
        hash_algorithm,
        key_id,
        signature,
        signature_algorithm,
    ) in rows
    {
        let frame = AnchorFrame {
            kind: "history_anchor".to_owned(),
            instance_id: instance_id.hyphenated().to_string(),
            first_seq,
            last_seq,
            head_hash: hex::encode(&head_hash),
            anchored_at,
            hash_algorithm: hash_algorithm.clone(),
        };
        // NOTE: no specification governs this: our own design; a frame that does not serialise or a head of the wrong length is an invalid anchor, never a skipped one.
        let valid = hash_algorithm == HASH_ALGORITHM
            && signature_algorithm == SIGNATURE_ALGORITHM
            && frame
                .bytes()
                .is_ok_and(|bytes| verifier.verifies(&key_id, &bytes, &signature));
        anchors.push(StoredAnchor {
            anchor_id,
            instance_id,
            first_seq,
            last_seq,
            head_hash: head_hash.as_slice().try_into().unwrap_or([0; 32]),
            valid: valid && head_hash.len() == 32,
        });
    }
    Ok(anchors)
}

/// Runs the verify step over the store at `pool` and the sink.
///
/// # Errors
///
/// Returns [`VerifyError`] when the store or the sink cannot be read; what
/// does not verify is a [`Finding`] of the report, never an error.
pub async fn verify(
    pool: &PgPool,
    sink: &Sink,
    verifier: &dyn RecordVerifier,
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
    Ok(report)
}

/// Checks one remaining chain from the anchor that ends below it.
fn check_chain(
    instance_id: Uuid,
    rows: &[history::Row],
    anchors: &[StoredAnchor],
    findings: &mut Vec<Finding>,
) {
    let Some(oldest) = rows.first().map(|row| row.seq) else {
        return;
    };
    let start = if oldest == chain::ORIGIN {
        Start::Origin
    } else {
        let below = anchors.iter().find(|anchor| {
            anchor.valid
                && anchor.instance_id == instance_id
                && anchor.last_seq.checked_add(1) == Some(oldest)
        });
        let Some(below) = below else {
            findings.push(Finding::UnanchoredGap {
                instance_id,
                oldest_seq: oldest,
            });
            return;
        };
        Start::After {
            last_seq: below.last_seq,
            head_hash: below.head_hash,
        }
    };
    let links: Vec<_> = rows.iter().map(history::Row::link).collect();
    if let Err(error) = chain::verify(&links, start) {
        findings.push(Finding::Chain {
            instance_id,
            reason: error.to_string(),
        });
    }
}

/// Checks a work plan execution's segments and clear events; a chain with
/// no segment and no event is no work plan execution's.
fn check_events(
    instance_id: Uuid,
    rows: &[history::Row],
    segments: &[HistorySegment],
    findings: &mut Vec<Finding>,
) {
    let events: Vec<&history::Row> = rows
        .iter()
        .filter(|row| history::EVENT_KINDS.contains(&row.event_kind.as_str()))
        .collect();
    if segments.is_empty() && events.is_empty() {
        return;
    }
    if let (Some(oldest), Some(head)) = (rows.first(), rows.last())
        && let Err(fault) = check_segments(segments, oldest.seq, head.seq)
    {
        findings.push(Finding::Segments { instance_id, fault });
    }
    for row in events.iter().filter(|row| row.key_id.is_none()) {
        // NOTE: PROC 2.0.0 draft, rule H2; a body that does not decode is the finding, not an error of the run.
        let sequence = history::decode(&row.event_kind, &row.body)
            .ok()
            .flatten()
            .map(|event| ferrotask_engine::history::read::sequence(&event));
        if sequence != Some(row.seq) {
            findings.push(Finding::Event {
                instance_id,
                seq: row.seq,
            });
        }
    }
}

/// Checks each stored head's signature, root and previous root in the
/// order they were signed, and returns the roots the verified restore
/// epochs supersede.
fn check_stored(
    stored: &[StoredHead],
    verifier: &dyn RecordVerifier,
    findings: &mut Vec<Finding>,
) -> Vec<String> {
    let mut superseded = Vec::new();
    let mut previous: Option<String> = None;
    for head in stored {
        match head {
            StoredHead::Checkpoint(checkpoint) => {
                check_checkpoint(checkpoint, previous.as_deref(), verifier, findings);
                previous = Some(checkpoint.frame.merkle_root.clone());
            }
            StoredHead::Epoch(epoch) => {
                if check_epoch(epoch, previous.as_deref(), verifier, findings)
                    && let RestoreFrame::RestoreEpoch(fields) = &epoch.frame
                {
                    superseded.extend(fields.superseded_roots.iter().cloned());
                }
                previous = Some(epoch.frame.root().to_owned());
            }
        }
    }
    superseded
}

/// Checks a checkpoint's signature, root, leaf count and previous root.
fn check_checkpoint(
    checkpoint: &StoredCheckpoint,
    previous: Option<&str>,
    verifier: &dyn RecordVerifier,
    findings: &mut Vec<Finding>,
) {
    let signed = checkpoint.signature_algorithm == SIGNATURE_ALGORITHM
        && checkpoint.frame.hash_algorithm == HASH_ALGORITHM
        && checkpoint.frame.bytes().is_ok_and(|bytes| {
            verifier.verifies(&checkpoint.key_id, &bytes, &checkpoint.signature)
        });
    if !signed {
        findings.push(Finding::CheckpointSignature {
            checkpoint_id: checkpoint.checkpoint_id,
        });
    }
    let counted = i64::try_from(checkpoint.leaves.len()).ok() == Some(checkpoint.frame.leaf_count);
    let rooted = leaves_root(&checkpoint.leaves)
        .is_ok_and(|root| hex::encode(root) == checkpoint.frame.merkle_root);
    if !counted || !rooted {
        findings.push(Finding::CheckpointLeaves {
            checkpoint_id: checkpoint.checkpoint_id,
        });
    }
    if checkpoint.frame.previous_root.as_deref() != previous {
        findings.push(Finding::CheckpointPrevious {
            checkpoint_id: checkpoint.checkpoint_id,
        });
    }
}

/// Checks a restore record's signature, root and previous root, and
/// returns whether its signature verifies.
fn check_epoch(
    epoch: &StoredEpoch,
    previous: Option<&str>,
    verifier: &dyn RecordVerifier,
    findings: &mut Vec<Finding>,
) -> bool {
    let epoch_id = epoch.epoch_id;
    let signed = epoch.signature_algorithm == SIGNATURE_ALGORITHM
        && epoch.frame.hash_algorithm() == HASH_ALGORITHM
        && epoch
            .frame
            .bytes()
            .is_ok_and(|bytes| verifier.verifies(&epoch.key_id, &bytes, &epoch.signature));
    if !signed {
        findings.push(Finding::EpochSignature { epoch_id });
    }
    let empty = hex::encode(merkle::root::<&[u8]>(&[]));
    let (rooted, expected) = match &epoch.frame {
        RestoreFrame::RestoreEpoch(fields) => (
            leaves_root(&epoch.leaves).is_ok_and(|root| hex::encode(root) == fields.restored_root),
            fields
                .superseded_roots
                .last()
                .map(String::as_str)
                .or(previous)
                .unwrap_or(&empty),
        ),
        RestoreFrame::LostInstances(fields) => {
            let ids: Option<Vec<Uuid>> = fields
                .lost_instances
                .iter()
                .map(|id| id.parse().ok())
                .collect();
            let rooted = ids.is_some_and(|ids| {
                ids.is_sorted() && hex::encode(instances_root(&ids)) == fields.merkle_root
            });
            (rooted, previous.unwrap_or(&empty))
        }
    };
    if !rooted {
        findings.push(Finding::EpochRoot { epoch_id });
    }
    if epoch.frame.previous_head() != expected {
        findings.push(Finding::EpochPrevious { epoch_id });
    }
    signed
}

/// Returns the root `head` names as its previous, `None` for none, or the
/// failure to read its frame.
fn head_previous(head: &HeadRecord) -> Result<Option<String>, serde_json::Error> {
    match head.head_kind {
        HeadKind::Checkpoint => {
            Ok(serde_json::from_slice::<CheckpointFrame>(&head.frame)?.previous_root)
        }
        HeadKind::RestoreEpoch => Ok(Some(
            serde_json::from_slice::<RestoreFrame>(&head.frame)?
                .previous_head()
                .to_owned(),
        )),
    }
}

/// Checks that each head the sink holds names the head before it as its
/// previous; the oldest remaining head starts the chain.
fn check_sink_chain(heads: &[&HeadRecord], findings: &mut Vec<Finding>) {
    for pair in heads.windows(2) {
        let [before, head] = pair else {
            continue;
        };
        let expected = hex::encode(before.merkle_root);
        // NOTE: no specification governs this: our own design; a frame that does not read breaks the chain, never skips it.
        if head_previous(head).ok().flatten().as_deref() != Some(expected.as_str()) {
            findings.push(Finding::PublishedPrevious {
                root: hex::encode(head.merkle_root),
            });
        }
    }
}

/// What the published heads' check found beside its findings.
struct Published<'s> {
    /// The stored head of the newest published head the store holds.
    newest: Option<&'s StoredHead>,
    /// How many published heads a verified epoch supersedes.
    superseded: usize,
}

/// Checks each published head against its signature and the store, and
/// returns the stored head of the newest one.
fn check_published<'s>(
    heads: &[&HeadRecord],
    stored: &'s [StoredHead],
    superseded: &[String],
    verifier: &dyn RecordVerifier,
    findings: &mut Vec<Finding>,
) -> Published<'s> {
    let mut published = Published {
        newest: None,
        superseded: 0,
    };
    for head in heads {
        let root = hex::encode(head.merkle_root);
        if head.signature_algorithm != SIGNATURE_ALGORITHM
            || !verifier.verifies(&head.key_id, &head.frame, &head.signature)
        {
            findings.push(Finding::PublishedSignature { root });
            continue;
        }
        let matching = stored
            .iter()
            .find(|stored| stored.record().is_ok_and(|record| record == **head));
        match matching {
            Some(stored) => published.newest = Some(stored),
            None if superseded.contains(&root) => {
                published.superseded = published.superseded.saturating_add(1);
            }
            None => findings.push(Finding::PublishedUnknown { root }),
        }
    }
    for head in stored.iter().filter(|head| head.published()) {
        let held = head
            .record()
            .is_ok_and(|record| heads.iter().any(|head| **head == record));
        if !held {
            findings.push(match head {
                StoredHead::Checkpoint(checkpoint) => Finding::PublishedMissing {
                    checkpoint_id: checkpoint.checkpoint_id,
                },
                StoredHead::Epoch(epoch) => Finding::EpochMissing {
                    epoch_id: epoch.epoch_id,
                },
            });
        }
    }
    published
}

/// Checks each of `leaves` against the row at its sequence, or a valid
/// anchor that covers it.
fn check_leaves(
    leaves: &[Leaf],
    remaining: &BTreeMap<Uuid, Vec<history::Row>>,
    anchors: &[StoredAnchor],
    findings: &mut Vec<Finding>,
) {
    for leaf in leaves {
        let instance = leaf.instance_id.parse::<Uuid>().ok();
        let row = instance
            .and_then(|instance| remaining.get(&instance))
            .and_then(|rows| rows.iter().find(|row| row.seq == leaf.seq));
        match row {
            Some(row) if hex::encode(row.chain_hash) == leaf.chain_hash => {}
            Some(_) => findings.push(Finding::LeafChanged {
                instance_id: leaf.instance_id.clone(),
                seq: leaf.seq,
            }),
            None => {
                let covered = anchors.iter().any(|anchor| {
                    anchor.valid
                        && Some(anchor.instance_id) == instance
                        && (anchor.first_seq..=anchor.last_seq).contains(&leaf.seq)
                        && (anchor.last_seq != leaf.seq
                            || hex::encode(anchor.head_hash) == leaf.chain_hash)
                });
                if !covered {
                    findings.push(Finding::LeafMissing {
                        instance_id: leaf.instance_id.clone(),
                        seq: leaf.seq,
                    });
                }
            }
        }
    }
}
