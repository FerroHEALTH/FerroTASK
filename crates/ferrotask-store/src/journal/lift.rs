// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The lift of safe mode (`docs/architecture.md` sections 8.5 and 25.1).
//!
//! Safe mode is left under one rule: at the time of the lift the sink is
//! read whole, from the first entry it keeps to its last; its chain
//! verifies; the store holds nothing that forks from it and published
//! nothing it lacks; and every erasure in it is in force in the store. That
//! an erasure is in force is asked of the store itself: the key it names is
//! gone. The one way past a sink that does not hold what the rule asks is
//! [`crate::journal::gap`]. The read and the lift hold the sink lock, so no
//! publisher moves the sink or the store's mark between them. No
//! specification governs this: our own design, under GDPR Art 17(1).

use std::collections::{BTreeMap, BTreeSet};

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::journal::replay::{Keyring, Refusal};
use crate::journal::safe_mode::{SafeMode, epoch_written, replayed, safe_mode};
use crate::journal::segment::{ChainError, walk};
use crate::journal::{
    EntryType, JournalError, JournalSigner, SinkHead, SinkView, append, check, hash32,
};
use crate::sink::record::Record;
use crate::sink::{SINK_LOCK, Sink, SinkError};

/// A lift that is refused; nothing was stored.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LiftError {
    /// The store or the journal refuses the lift.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The sink cannot be read.
    #[error("the journal sink cannot be read")]
    Sink(#[from] SinkError),
    /// The sink is empty or an older copy.
    #[error(
        "the journal sink lacks entry {published}, which this store published, so nothing says \
         which erasures were made since this store's backup; put the journal back, or accept the \
         gap by name with `ferrotask journal accept-gap`"
    )]
    Lost {
        /// The highest entry the store published.
        published: i64,
    },
    /// The store holds another entry than the sink at this sequence.
    #[error(
        "the journal sink holds other entries than this store from entry {0} on; the signer role \
         runs `ferrotask journal resolve-fork`"
    )]
    Fork(i64),
    /// The journal in the sink does not verify.
    #[error(
        "the journal in the sink does not verify, so nothing says which erasures it holds: {0}; \
         name the certificate that is missing, or accept the entry by name with `ferrotask journal \
         accept-gap`"
    )]
    Chain(#[source] ChainError),
    /// The store holds the key of a patient an erasure names.
    #[error(
        "{0} erased patients can be read in this store; the privacy role runs `ferrotask erasure \
         replay`, and `ferrotask erasure run --pending` for what waits"
    )]
    Erasures(i64),
}

impl From<sqlx::Error> for LiftError {
    fn from(error: sqlx::Error) -> Self {
        Self::Journal(error.into())
    }
}

/// A lift that was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lifted {
    /// The lift entry's sequence.
    pub seq: i64,
    /// The sink's highest entry, as the lift read it.
    pub highest: Option<SinkHead>,
}

/// An erasure a journal entry of the sink names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Named {
    /// The entry's sequence.
    pub seq: i64,
    /// The entry's hash.
    pub entry_hash: [u8; 32],
    /// Its type, one of the three that ask for an erasure.
    pub kind: EntryType,
    /// The erased subject's key.
    pub key_id: Uuid,
}

/// The types of the entries that ask for an erasure.
const ERASURES: [EntryType; 3] = [
    EntryType::ErasureRequest,
    EntryType::CandidateConfirmed,
    EntryType::ErasureRequestFromEvent,
];

/// The member of an erasure entry that names its subject's key.
#[derive(serde::Deserialize)]
struct KeyEntry {
    key_id: Uuid,
}

/// Returns the erasures the journal entries of `records` name, once the
/// whole chain verifies under `keys`; an entry that does not is left out
/// when `accepted` holds its sequence and hash.
///
/// # Errors
///
/// Returns the [`ChainError`] of the first break.
pub(crate) fn erasures(
    records: &[Record],
    keys: &Keyring,
    accepted: &BTreeSet<(i64, [u8; 32])>,
) -> Result<Vec<Named>, ChainError> {
    let mut named = Vec::new();
    let walked = walk(
        records,
        keys,
        |record, _refusal| accepted.contains(&(record.seq, record.entry_hash)),
        |record, verified| {
            if ERASURES.contains(&verified.kind) {
                let entry: KeyEntry =
                    serde_json::from_str(verified.entry.get()).map_err(|_bad| {
                        ChainError::Refused {
                            seq: record.seq,
                            refusal: Refusal::Frame,
                        }
                    })?;
                named.push(Named {
                    seq: record.seq,
                    entry_hash: record.entry_hash,
                    kind: verified.kind,
                    key_id: entry.key_id,
                });
            }
            Ok(())
        },
    );
    match walked {
        // An empty sink names no erasure; whether the store published to it is asked of the store.
        Ok(_) | Err(ChainError::Empty) => Ok(named),
        Err(broken) => Err(broken),
    }
}

/// Reads the erasures `sink` names, for the privacy role to carry out again
/// after a restore. An entry that does not verify is left out: the lift
/// refuses it.
///
/// # Errors
///
/// Returns [`LiftError::Sink`] when the sink cannot be read, and
/// [`LiftError::Chain`] when an entry of it is missing.
pub async fn erasures_of(sink: &Sink, keys: &Keyring) -> Result<Vec<Named>, LiftError> {
    let records = sink.records().await?.records;
    let mut refused = BTreeSet::new();
    walk(
        &records,
        keys,
        |record, _refusal| refused.insert((record.seq, record.entry_hash)),
        |_, _| Ok(()),
    )
    .map(|_| ())
    .or_else(|broken| match broken {
        ChainError::Empty => Ok(()),
        other => Err(LiftError::Chain(other)),
    })?;
    erasures(&records, keys, &refused).map_err(LiftError::Chain)
}

/// How the store's live entries stand against the sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stands {
    /// The sink holds every entry the store published, and the store's
    /// entries are the sink's or follow it.
    Whole,
    /// The sink lacks the store's published entry with this sequence, the
    /// highest one.
    Lost(i64),
    /// The store's entry at this sequence is not the sink's, or does not
    /// chain to the sink's last.
    Fork(i64),
}

/// A live entry of the store: its sequence, the hash below it, its own and
/// whether it is published.
type Live = (i64, Option<Vec<u8>>, Vec<u8>, bool);

/// Compares the store's live entries with the journal in `records`.
pub(crate) async fn stands(
    tx: &mut PgConnection,
    records: &[Record],
) -> Result<Stands, JournalError> {
    let sink: BTreeMap<i64, [u8; 32]> = records
        .iter()
        .filter_map(|record| match record {
            Record::Journal(journal) => Some((journal.seq, journal.entry_hash)),
            Record::Head(_) | Record::Segment(_) => None,
        })
        .collect();
    let (last, last_hash) = sink
        .last_key_value()
        .map_or((0, None), |(seq, hash)| (*seq, Some(*hash)));
    let rows: Vec<Live> = sqlx::query_as(
        "SELECT seq, prev_hash, entry_hash, published_at IS NOT NULL FROM journal_outbox \
         WHERE superseded_by IS NULL ORDER BY seq",
    )
    .fetch_all(&mut *tx)
    .await?;
    let published = rows.iter().rev().find(|row| row.3).map(|row| row.0);
    for (seq, _, entry_hash, _) in &rows {
        if let Some(held) = sink.get(seq)
            && *held != hash32(entry_hash)?
        {
            return Ok(Stands::Fork(*seq));
        }
    }
    if let Some(published) = published.filter(|published| last < *published) {
        return Ok(Stands::Lost(published));
    }
    if let Some((seq, prev, ..)) = rows.iter().find(|row| row.0 > last)
        && (last.checked_add(1) != Some(*seq)
            || prev.as_deref().map(hash32).transpose()? != last_hash)
    {
        return Ok(Stands::Fork(*seq));
    }
    Ok(Stands::Whole)
}

/// The refused entries a person accepted in the safe mode `mode`.
async fn accepted(
    tx: &mut PgConnection,
    mode: SafeMode,
) -> Result<BTreeSet<(i64, [u8; 32])>, JournalError> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT (refused ->> 'seq')::bigint, refused ->> 'entry_hash' FROM ( \
           SELECT convert_from(entry, 'UTF8')::jsonb -> 'entry' AS body FROM journal_outbox \
           WHERE superseded_by IS NULL AND signing_role = 'signer' AND seq >= $1) signed, \
         jsonb_array_elements(body -> 'refused') AS refused WHERE body ->> 'type' = $2",
    )
    .bind(mode.journal_seq)
    .bind(EntryType::GapAccepted.name())
    .fetch_all(&mut *tx)
    .await?;
    // NOTE: no specification governs this: our own design; a hash that does not read accepts nothing.
    Ok(rows
        .into_iter()
        .filter_map(|(seq, hash)| Some((seq, hex::decode(hash).ok()?.try_into().ok()?)))
        .collect())
}

/// Counts the subjects whose key the store holds although an erasure names
/// it: one of `named`, an entry of the store's own journal, superseded or
/// not, or an `erase` event that waits for the journal.
async fn in_use(tx: &mut PgConnection, named: &[Named]) -> Result<i64, sqlx::Error> {
    let keys: Vec<Uuid> = named.iter().map(|erasure| erasure.key_id).collect();
    sqlx::query_scalar(
        "SELECT count(*) FROM subject_key WHERE key_id = ANY($1) \
         OR key_id IN (SELECT key_id FROM erase_event_pending) \
         OR key_id::text IN (SELECT body ->> 'key_id' FROM ( \
           SELECT convert_from(entry, 'UTF8')::jsonb -> 'entry' AS body FROM journal_outbox \
           WHERE signing_role IN ('application', 'privacy')) own WHERE body ->> 'type' = ANY($2))",
    )
    .bind(keys)
    .bind(ERASURES.map(EntryType::name).as_slice())
    .fetch_one(&mut *tx)
    .await
}

/// The "safe mode lifted" journal entry.
#[derive(serde::Serialize)]
struct LiftEntry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    lifted_by: &'a str,
}

/// Lifts safe mode in a transaction of its own, for `lifter`, under the
/// rule of this module.
///
/// # Errors
///
/// Returns [`LiftError::Sink`], [`LiftError::Lost`], [`LiftError::Fork`],
/// [`LiftError::Chain`] or [`LiftError::Erasures`] while the rule does not
/// hold, and in [`LiftError::Journal`]: [`JournalError::SafeMode`] outside
/// safe mode, [`JournalError::HeadsMissing`] while the store lacks a chain
/// head of the newest head the sink holds, [`JournalError::ReplayPending`]
/// before the replay window is replayed, [`JournalError::EpochPending`]
/// while a safe mode entered on a restore has no restore epoch, and another
/// [`JournalError`] as [`append`] does.
pub async fn lift_safe_mode(
    pool: &PgPool,
    sink: &Sink,
    keys: &Keyring,
    signer: &dyn JournalSigner,
    lifter: &str,
) -> Result<Lifted, LiftError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SINK_LOCK)
        .execute(&mut *tx)
        .await?;
    let records = sink.records().await?;
    let stands = stands(&mut tx, &records.records).await?;
    if let Stands::Lost(published) = stands {
        return Err(LiftError::Lost { published });
    }
    if let Some(newest) = records.heads().last()
        && let Some(restore) = check::published_heads(&mut tx, newest).await?.restore()
    {
        return Err(JournalError::HeadsMissing(restore).into());
    }
    let mode = safe_mode(&mut tx).await?.ok_or(JournalError::SafeMode)?;
    if !replayed(&mut tx, mode).await? {
        return Err(JournalError::ReplayPending.into());
    }
    if let Stands::Fork(seq) = stands {
        return Err(LiftError::Fork(seq));
    }
    if !epoch_written(&mut tx, mode).await? {
        return Err(JournalError::EpochPending.into());
    }
    let accepted = accepted(&mut tx, mode).await?;
    let named = erasures(&records.records, keys, &accepted).map_err(LiftError::Chain)?;
    let waiting = in_use(&mut tx, &named).await?;
    if waiting > 0 {
        return Err(LiftError::Erasures(waiting));
    }
    let highest = records
        .journal()
        .max_by_key(|journal| journal.seq)
        .map(|journal| SinkHead {
            seq: journal.seq,
            entry_hash: journal.entry_hash,
        });
    let entry = serde_json::value::to_raw_value(&LiftEntry {
        kind: EntryType::SafeModeLifted.name(),
        lifted_by: lifter,
    })
    .map_err(JournalError::Frame)?;
    let view = SinkView {
        highest,
        writable: true,
    };
    let appended = append(&mut tx, signer, &entry, view).await?;
    sqlx::query(
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, lifted_by, lifted_at) \
         VALUES ('lifted', $1, $2, $3, clock_timestamp())",
    )
    .bind(appended.seq)
    .bind(appended.entry_hash.as_slice())
    .bind(lifter)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Lifted {
        seq: appended.seq,
        highest,
    })
}
