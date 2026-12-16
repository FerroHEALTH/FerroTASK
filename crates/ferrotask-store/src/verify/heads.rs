// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The heads half of the verify step.
//!
//! It checks each stored head's signature, root and previous root, and the
//! heads the sink holds against the store. No specification governs this:
//! our own design.

use uuid::Uuid;

use crate::anchor::{
    CheckpointFrame, HASH_ALGORITHM, SIGNATURE_ALGORITHM, StoredCheckpoint, StoredHead, leaves_root,
};
use crate::merkle;
use crate::restore::{RestoreFrame, StoredEpoch, instances_root};
use crate::sink::record::{HeadKind, HeadRecord};
use crate::verify::{Finding, RecordVerifier};

/// Checks each stored head's signature, root and previous root in the
/// order they were signed, and returns the roots the verified restore
/// epochs supersede.
pub(super) fn check_stored(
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
pub(super) fn check_sink_chain(heads: &[&HeadRecord], findings: &mut Vec<Finding>) {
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
pub(super) struct Published<'s> {
    /// The stored head of the newest published head the store holds.
    pub(super) newest: Option<&'s StoredHead>,
    /// How many published heads a verified epoch supersedes.
    pub(super) superseded: usize,
}

/// Checks each published head against its signature and the store, and
/// returns the stored head of the newest one.
pub(super) fn check_published<'s>(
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
