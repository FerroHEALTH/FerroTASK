// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The history half of the verify step.
//!
//! It checks the anchors, each remaining chain, a work plan execution's
//! segments and clear events, and the leaves of a signed head against the
//! rows that remain. No specification governs this: our own design.

use std::collections::BTreeMap;

use openehr_proc::draft::proc_2_0::history::history_segment::HistorySegment;
use sqlx::PgPool;
use uuid::Uuid;

use crate::anchor::{AnchorFrame, HASH_ALGORITHM, Leaf, SIGNATURE_ALGORITHM};
use crate::chain::{self, Start};
use crate::history;
use crate::signed_time::SignedTime;
use crate::verify::{Finding, RecordVerifier, VerifyError};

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

/// A stored anchor, with the frame its signature covers.
pub(super) struct StoredAnchor {
    pub(super) anchor_id: i64,
    instance_id: Uuid,
    first_seq: i64,
    last_seq: i64,
    head_hash: [u8; 32],
    pub(super) valid: bool,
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
pub(super) async fn anchors(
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
        let frame = SignedTime::from_microsecond(anchored_at).map(|anchored_at| AnchorFrame {
            kind: "history_anchor".to_owned(),
            instance_id: instance_id.hyphenated().to_string(),
            first_seq,
            last_seq,
            head_hash: hex::encode(&head_hash),
            anchored_at,
            hash_algorithm: hash_algorithm.clone(),
        });
        // NOTE: no specification governs this: our own design; a time out of range, a frame that does not serialise or a head of the wrong length is an invalid anchor, never a skipped one.
        let valid = hash_algorithm == HASH_ALGORITHM
            && signature_algorithm == SIGNATURE_ALGORITHM
            && frame.is_some_and(|frame| {
                frame
                    .bytes()
                    .is_ok_and(|bytes| verifier.verifies(&key_id, &bytes, &signature))
            });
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

/// Checks one remaining chain from the anchor that ends below it.
pub(super) fn check_chain(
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
pub(super) fn check_events(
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

/// Checks each of `leaves` against the row at its sequence, or a valid
/// anchor that covers it.
pub(super) fn check_leaves(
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
