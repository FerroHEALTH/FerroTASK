// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The sink's segments (`docs/architecture.md` section 8.5, "Sink
//! retention").
//!
//! When the segment interval turns, `ferrotask anchor sign` commits a
//! segment anchor under the signer journal key, which opens a new sink
//! segment when it is published and names the first sequence of the
//! segment it closes and the root of the newest published checkpoint, and
//! right after it a state checkpoint: every approval, grant, deployment,
//! halt, setting and `user_mapping` row in force, each with the sequence of
//! the entry that set it. Segments expire oldest first, so a verifier
//! starts the journal chain at the anchor that opens the oldest remaining
//! segment. No specification governs this: our own design.

use serde_json::value::RawValue;
use sqlx::{AssertSqlSafe, PgPool};

use crate::clock;
use crate::journal::publish::{PublishError, Published, SegmentPolicy, publish};
use crate::journal::replay::{self, Below, Keyring, Refusal, verify};
use crate::journal::{
    Appended, EntryType, Frame, JournalError, JournalSigner, SigningRole, SinkView, above, advance,
    append, head, write,
};
use crate::signed_time::SignedTime;
use crate::sink::Sink;
use crate::sink::record::{JournalRecord, Record};

/// A segment command that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SegmentError {
    /// The key is not the signer's journal key.
    #[error("the segment anchor is signed under the signer journal key")]
    NotSigner,
    /// The journal write failed.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The sink or the publisher refused.
    #[error(transparent)]
    Publish(#[from] PublishError),
}

/// What [`anchor`] committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchored {
    /// The segment anchor.
    pub anchor: Appended,
    /// The state checkpoint after it.
    pub checkpoint: Appended,
    /// The publisher run after the commit.
    pub published: Published,
}

/// The segment anchor entry.
#[derive(serde::Serialize, serde::Deserialize)]
struct AnchorEntry {
    #[serde(rename = "type")]
    kind: String,
    opened_at: SignedTime,
    retain_until: SignedTime,
    previous_first_seq: Option<i64>,
    checkpoint_root: Option<String>,
}

/// Each control-plane table the state checkpoint restates, with the rows
/// in force: the latest per key, among the rows whose entry no fork record
/// superseded.
const IN_FORCE: [(&str, &str, &str); 6] = [
    (
        "approvals",
        "approval",
        "DISTINCT ON (artefact_hash) * FROM approval x WHERE {live} ORDER BY artefact_hash, approval_id DESC",
    ),
    (
        "grants",
        "automation_grant",
        "DISTINCT ON (artefact_hash) * FROM automation_grant x WHERE {live} ORDER BY artefact_hash, grant_id DESC",
    ),
    (
        "deployments",
        "deployment",
        "DISTINCT ON (deployment_id) * FROM deployment x WHERE {live} ORDER BY deployment_id, version DESC",
    ),
    (
        "halts",
        "halt",
        "DISTINCT ON (scope, artefact_hash) * FROM halt x WHERE {live} ORDER BY scope, artefact_hash, halt_id DESC",
    ),
    (
        "settings",
        "setting",
        "DISTINCT ON (setting_group) * FROM setting x WHERE state = 'approved' AND {live} ORDER BY setting_group, id DESC",
    ),
    (
        "user_mappings",
        "user_mapping",
        "DISTINCT ON (mapping_id) * FROM user_mapping x WHERE {live} ORDER BY mapping_id, version DESC",
    ),
];

const LIVE: &str = "NOT journal_entry_superseded(x.journal_entry)";

/// Returns the state checkpoint entry: every row in force of the six
/// tables, each with the sequence of the entry that set it.
async fn checkpoint(tx: &mut sqlx::PgConnection) -> Result<Box<RawValue>, JournalError> {
    let mut members = vec![format!("'type', '{}'", EntryType::StateCheckpoint.name())];
    for (member, _, query) in IN_FORCE {
        let rows = query.replace("{live}", LIVE);
        members.push(format!(
            "'{member}', (SELECT coalesce(jsonb_agg(jsonb_build_object('seq', o.seq, 'row', \
             to_jsonb(t) - 'journal_entry') ORDER BY o.seq), '[]'::jsonb) \
             FROM (SELECT {rows}) t JOIN journal_outbox o \
             ON o.entry_hash = t.journal_entry AND o.superseded_by IS NULL)"
        ));
    }
    let json: String = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT jsonb_build_object({})::text",
        members.join(", ")
    )))
    .fetch_one(&mut *tx)
    .await?;
    RawValue::from_string(json).map_err(JournalError::Frame)
}

/// The tables the state checkpoint restates.
#[must_use]
pub fn restated_tables() -> [&'static str; 6] {
    IN_FORCE.map(|(_, table, _)| table)
}

/// Commits a segment anchor and the state checkpoint after it.
///
/// Both are signed under `signer`, the signer journal key, and published,
/// so the anchor opens a new sink segment kept under `policy`;
/// `checkpoint_root` is the root of the newest published head checkpoint.
///
/// # Errors
///
/// Returns [`SegmentError::NotSigner`] for another key, and
/// [`SegmentError::Journal`] or [`SegmentError::Publish`] when the store,
/// the key or the sink refuses.
pub async fn anchor(
    pool: &PgPool,
    sink: &Sink,
    signer: &dyn JournalSigner,
    view: SinkView,
    policy: SegmentPolicy,
    checkpoint_root: Option<[u8; 32]>,
) -> Result<Anchored, SegmentError> {
    if signer.role() != SigningRole::Signer {
        return Err(SegmentError::NotSigner);
    }
    let previous_first_seq = newest_segment_first_seq(sink).await?;
    let mut tx = pool.begin().await.map_err(JournalError::from)?;
    let opened = SignedTime::try_from(clock::now(&mut *tx).await.map_err(JournalError::from)?)
        .map_err(PublishError::from)?;
    let retain_until = policy.retain_until(opened)?;
    let entry = serde_json::value::to_raw_value(&AnchorEntry {
        kind: EntryType::SegmentAnchor.name().to_owned(),
        opened_at: opened,
        retain_until,
        previous_first_seq,
        checkpoint_root: checkpoint_root.map(hex::encode),
    })
    .map_err(JournalError::Frame)?;
    let anchored = append(&mut tx, signer, &entry, view).await?;
    let state = checkpoint(&mut tx).await?;
    let checkpointed = append(&mut tx, signer, &state, view).await?;
    tx.commit().await.map_err(JournalError::from)?;
    let published = publish(pool, sink, policy).await?;
    Ok(Anchored {
        anchor: anchored,
        checkpoint: checkpointed,
        published,
    })
}

/// Writes a segment anchor and the state checkpoint after it inside `tx`,
/// for a journal that begins again with them in an empty sink, and returns
/// the anchor's sequence.
///
/// # Errors
///
/// As [`anchor`].
pub(crate) async fn begin_again(
    tx: &mut sqlx::PgConnection,
    signer: &dyn JournalSigner,
    policy: SegmentPolicy,
) -> Result<i64, PublishError> {
    let opened = SignedTime::try_from(clock::now(&mut *tx).await?)?;
    let entry = serde_json::value::to_raw_value(&AnchorEntry {
        kind: EntryType::SegmentAnchor.name().to_owned(),
        opened_at: opened,
        retain_until: policy.retain_until(opened)?,
        previous_first_seq: None,
        checkpoint_root: None,
    })
    .map_err(JournalError::Frame)?;
    let anchor = write_above(tx, signer, &entry).await?;
    let state = checkpoint(tx).await?;
    write_above(tx, signer, &state).await?;
    Ok(anchor)
}

/// Writes `entry` above every entry the store holds, and returns its
/// sequence.
async fn write_above(
    tx: &mut sqlx::PgConnection,
    signer: &dyn JournalSigner,
    entry: &RawValue,
) -> Result<i64, JournalError> {
    let head = head(tx).await?;
    let slot = above(tx, &head, None).await?;
    let entry_hash = write(tx, signer, &slot, head.current, entry).await?;
    if slot.advances {
        advance(tx, slot.seq, &entry_hash, head.current).await?;
    }
    Ok(slot.seq)
}

/// Returns the first journal sequence of the sink's newest segment: its
/// segment anchor, or the first entry when no anchor was published yet.
async fn newest_segment_first_seq(sink: &Sink) -> Result<Option<i64>, PublishError> {
    let records = sink.records().await?;
    let mut first = None;
    for journal in records.journal() {
        let frame: Frame<'_> = serde_json::from_slice(&journal.entry)
            .map_err(|error| PublishError::Journal(JournalError::Frame(error)))?;
        if first.is_none() || EntryType::of(frame.entry)? == EntryType::SegmentAnchor {
            first = Some(journal.seq);
        }
    }
    Ok(first)
}

/// A remaining journal chain that does not verify.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ChainError {
    /// The sink holds no journal entry.
    #[error("the sink holds no journal entry")]
    Empty,
    /// The oldest remaining segment does not open with a segment anchor,
    /// and its chain does not start at the first entry.
    #[error("the oldest remaining segment opens at entry {0} with no covering anchor")]
    NoAnchor(i64),
    /// The anchor of a segment names another first sequence for the
    /// segment it closes: a segment is missing.
    #[error("the anchor at entry {seq} closes a segment that started at {named:?}, not {found}")]
    MissingSegment {
        /// The anchor's sequence.
        seq: i64,
        /// The first sequence it names.
        named: Option<i64>,
        /// The first sequence of the segment before it.
        found: i64,
    },
    /// The sequence jumps.
    #[error("entry {found} follows entry {after}")]
    Gap {
        /// The entry before.
        after: i64,
        /// The entry after it.
        found: i64,
    },
    /// An entry does not verify.
    #[error("entry {seq} does not verify: {refusal:?}")]
    Refused {
        /// The sequence.
        seq: i64,
        /// Why.
        refusal: Refusal,
    },
}

/// What a verification of the remaining chain found.
#[derive(Debug, Clone)]
pub struct Verified {
    /// The first remaining entry.
    pub first_seq: i64,
    /// The last entry.
    pub last_seq: i64,
    /// The newest state checkpoint and its sequence, when one remains.
    pub checkpoint: Option<(i64, Box<RawValue>)>,
}

/// Verifies the remaining journal chain of `records` under `keys`.
///
/// `records` are the sink's records in order. The chain starts at the
/// anchor that opens the oldest remaining segment, or at entry 1, and every
/// later entry chains, names its sequence and verifies; each segment anchor
/// names the first entry of the segment before it, the previous anchor or
/// the first entry.
///
/// # Errors
///
/// Returns the [`ChainError`] of the first break.
pub fn verify_chain(records: &[Record], keys: &Keyring) -> Result<Verified, ChainError> {
    walk(records, keys, |_, _| false, |_, _| Ok(()))
}

/// Verifies the remaining journal chain of `records` under `keys`, as
/// [`verify_chain`] does, and gives `each` verified entry with its record.
///
/// `accepts` says whether the walk goes on past an entry that does not
/// verify. The entries around it still have to chain to it.
///
/// # Errors
///
/// Returns the [`ChainError`] of the first break, or the one `each` returns.
pub(crate) fn walk(
    records: &[Record],
    keys: &Keyring,
    mut accepts: impl FnMut(&JournalRecord, Refusal) -> bool,
    mut each: impl FnMut(&JournalRecord, &replay::Verified) -> Result<(), ChainError>,
) -> Result<Verified, ChainError> {
    let mut previous: Option<(i64, [u8; 32])> = None;
    let mut segment_first: Option<i64> = None;
    let mut segment_known = true;
    let mut first_seq = None;
    let mut checkpoint = None;
    for record in records {
        let Record::Journal(journal) = record else {
            continue;
        };
        let below = match previous {
            Some((_, hash)) => Below::Hash(hash),
            None if journal.seq == 1 => Below::First,
            None => Below::Unknown,
        };
        if let Some((after, _)) = previous
            && after.checked_add(1) != Some(journal.seq)
        {
            return Err(ChainError::Gap {
                after,
                found: journal.seq,
            });
        }
        let verified = match verify(journal, below, keys) {
            Ok(verified) => verified,
            Err(refusal) if accepts(journal, refusal) => {
                // NOTE: no specification governs this: our own design; an entry that does not verify may be a segment anchor, so the next anchor has no segment to name.
                segment_known = false;
                first_seq.get_or_insert(journal.seq);
                previous = Some((journal.seq, journal.entry_hash));
                continue;
            }
            Err(refusal) => {
                return Err(ChainError::Refused {
                    seq: journal.seq,
                    refusal,
                });
            }
        };
        each(journal, &verified)?;
        let is_anchor = verified.kind == EntryType::SegmentAnchor;
        if first_seq.is_none() && journal.seq != 1 && !is_anchor {
            return Err(ChainError::NoAnchor(journal.seq));
        }
        if is_anchor {
            let named: AnchorEntry =
                serde_json::from_str(verified.entry.get()).map_err(|_bad| ChainError::Refused {
                    seq: journal.seq,
                    refusal: Refusal::Frame,
                })?;
            if segment_known
                && let Some(found) = segment_first
                && named.previous_first_seq != Some(found)
            {
                return Err(ChainError::MissingSegment {
                    seq: journal.seq,
                    named: named.previous_first_seq,
                    found,
                });
            }
            segment_first = Some(journal.seq);
            segment_known = true;
        }
        if verified.kind == EntryType::StateCheckpoint {
            checkpoint = Some((journal.seq, verified.entry));
        }
        segment_first.get_or_insert(journal.seq);
        first_seq.get_or_insert(journal.seq);
        previous = Some((journal.seq, journal.entry_hash));
    }
    let (Some(first_seq), Some((last_seq, _))) = (first_seq, previous) else {
        return Err(ChainError::Empty);
    };
    Ok(Verified {
        first_seq,
        last_seq,
        checkpoint,
    })
}
