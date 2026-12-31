// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The lift of safe mode (`docs/architecture.md` sections 8.5 and 25.1).
//!
//! Safe mode is left under one rule: the sink is read whole, from the first
//! entry it keeps to its last; its chain verifies; the store holds nothing
//! that forks from it, published nothing it lacks and lacks nothing it
//! holds; and every erasure in it is in force in the store. That an erasure
//! is in force is asked of the store itself: the key it names is gone. The
//! one way past a sink that does not hold what the rule asks is
//! [`crate::journal::gap`].
//!
//! Reading the sink whole can outlast a request, so it is a step of its own:
//! [`read_sink`], which a server runs in safe mode after each journal pass,
//! leaves in the store what it read and the digest of the sink's last
//! record. The lift reads that last record alone. Anything newer in the
//! sink, or no such reading, refuses the lift. Each compares and writes under
//! the sink lock, so no publisher moves the sink or the store's mark
//! meanwhile. No specification governs this: our own design, under GDPR
//! Art 17(1).

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest as _, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::journal::replay::{Keyring, Refusal};
use crate::journal::safe_mode::{SafeMode, epoch_written, replayed, safe_mode};
use crate::journal::segment::{ChainError, walk};
use crate::journal::{
    EntryType, Frame, JournalError, JournalSigner, SinkHead, SinkView, append, check, hash32,
};
use crate::sink::record::{JournalRecord, Record};
use crate::sink::{Records, SINK_LOCK, Sink, SinkError};

/// An entry of the sink signed under a journal key no certificate here names.
///
/// The recovery waits at it, so the erasures from it on are not made again.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "entry {seq} of the journal sink is signed under the journal key {key}, which has no \
     certificate here, so the recovery waits at it; {readable} patients whose erasure an entry \
     from {seq} on names can still be read in this store. Put that key's certificate in the file \
     of `[keys] journal_certificates_file`, or accept the entry by name: `ferrotask journal \
     accept-gap --by \"<name>\" --reason \"<why>\"`, then the same with `--apply`. After either \
     restart every server, and run `ferrotask erasure replay` once the journal replay is complete"
)]
pub struct UnknownKey {
    /// The entry's sequence.
    pub seq: i64,
    /// The fingerprint it names, in hexadecimal.
    pub key: String,
    /// The subject keys the store still holds that the erasure entries from
    /// this one on name. Those entries may not verify, so this is what they
    /// claim.
    pub readable: i64,
}

impl UnknownKey {
    /// Says of `entry` what waits from it on, among the entries `journal` of
    /// the sink.
    pub(crate) async fn at<'a>(
        tx: &mut PgConnection,
        entry: &JournalRecord,
        journal: impl Iterator<Item = &'a JournalRecord>,
    ) -> Result<Self, sqlx::Error> {
        let named: Vec<Uuid> = journal
            .filter(|record| record.seq >= entry.seq)
            .filter_map(claimed)
            .collect();
        let readable =
            sqlx::query_scalar("SELECT count(*) FROM subject_key WHERE key_id = ANY($1)")
                .bind(named)
                .fetch_one(&mut *tx)
                .await?;
        Ok(Self {
            seq: entry.seq,
            key: hex::encode(entry.key_id),
            readable,
        })
    }
}

/// The subject key `record` claims to erase, verified or not.
fn claimed(record: &JournalRecord) -> Option<Uuid> {
    // NOTE: no specification governs this: our own design; an entry that does not read names no patient to count, and the lift refuses it by itself.
    let frame: Frame<'_> = serde_json::from_slice(&record.entry).ok()?;
    let kind = EntryType::of(frame.entry).ok()?;
    let entry: KeyEntry = ERASURES
        .contains(&kind)
        .then(|| serde_json::from_str(frame.entry.get()).ok())??;
    Some(entry.key_id)
}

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
         accept the entry by name with `ferrotask journal accept-gap`"
    )]
    Chain(#[source] ChainError),
    /// An entry of the sink is signed under a key no certificate here names.
    #[error(transparent)]
    UnknownKey(#[from] UnknownKey),
    /// The sink holds an entry that verifies and that the store does not
    /// hold: a replay refused it, or it came into the sink after this safe
    /// mode began and the store went back behind it.
    #[error(
        "entry {0} of the journal sink verifies and is not in force in this store: it was refused by \
         a replay, or came into the sink after this safe mode began; accept the entry by name with \
         `ferrotask journal accept-gap` and make its change again"
    )]
    NotInForce(i64),
    /// No server read the sink to its last record in this safe mode.
    #[error(
        "no server has read the journal sink to its last entry yet; a server does so by itself in \
         safe mode, after each entry and each minute: run `ferrotask restore-report` until it says \
         that the sink is read, then lift again"
    )]
    Unread,
    /// The last reading of the whole sink refuses the lift, for the reason
    /// it names.
    #[error("{0}")]
    Refused(String),
    /// The store holds the key of a patient an erasure names.
    #[error(
        "{0} erased patients can be read in this store; the privacy role runs `ferrotask erasure \
         replay`, and `ferrotask erasure run --pending` for what waits"
    )]
    Erasures(i64),
}

impl LiftError {
    /// Whether the refusal stands until the sink or what the store holds of
    /// it changes, so the reading leaves it for the lift.
    const fn is_of_the_sink(&self) -> bool {
        matches!(
            self,
            Self::Lost { .. }
                | Self::Fork(_)
                | Self::Chain(_)
                | Self::UnknownKey(_)
                | Self::NotInForce(_)
                | Self::Journal(JournalError::HeadsMissing(_))
        )
    }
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
    /// The sink's highest entry, as the reading before the lift found it.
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
    let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT seq, entry_hash FROM journal_outbox WHERE superseded_by IS NULL ORDER BY seq",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (seq, entry_hash) in &rows {
        if let Some(held) = sink.get(seq)
            && *held != hash32(entry_hash)?
        {
            return Ok(Stands::Fork(*seq));
        }
    }
    let highest = sink.last_key_value().map(|(seq, entry_hash)| SinkHead {
        seq: *seq,
        entry_hash: *entry_hash,
    });
    follows(tx, highest).await
}

/// Compares the store's live entries above `highest`, the sink's highest
/// entry, with it: none of them is published, and they follow it.
async fn follows(tx: &mut PgConnection, highest: Option<SinkHead>) -> Result<Stands, JournalError> {
    let (last, last_hash) =
        highest.map_or((0, None), |highest| (highest.seq, Some(highest.entry_hash)));
    let published: Option<i64> = sqlx::query_scalar(
        "SELECT max(seq) FROM journal_outbox \
         WHERE superseded_by IS NULL AND published_at IS NOT NULL AND seq > $1",
    )
    .bind(last)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(published) = published {
        return Ok(Stands::Lost(published));
    }
    let next: Option<(i64, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT seq, prev_hash FROM journal_outbox WHERE superseded_by IS NULL AND seq > $1 \
         ORDER BY seq LIMIT 1",
    )
    .bind(last)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((seq, prev)) = next
        && (last.checked_add(1) != Some(seq)
            || prev.as_deref().map(hash32).transpose()? != last_hash)
    {
        return Ok(Stands::Fork(seq));
    }
    Ok(Stands::Whole)
}

/// Returns the sequences of `entries`, each an entry of the sink, that the
/// store does not hold: a replay refused them, in this safe mode or before.
/// One refused for a changed operational template is left out, since the
/// template of today refuses it.
pub(crate) async fn not_held(
    tx: &mut PgConnection,
    entries: &[(i64, [u8; 32])],
) -> Result<BTreeSet<i64>, sqlx::Error> {
    let (seqs, hashes): (Vec<i64>, Vec<&[u8]>) = entries
        .iter()
        .map(|(seq, hash)| (*seq, hash.as_slice()))
        .unzip();
    let missing: Vec<i64> = sqlx::query_scalar(
        "SELECT sink.seq FROM unnest($1::bigint[], $2::bytea[]) AS sink(seq, entry_hash) \
         WHERE NOT EXISTS (SELECT FROM journal_outbox o \
             WHERE o.seq = sink.seq AND o.superseded_by IS NULL) \
           AND NOT EXISTS (SELECT FROM journal_refused r WHERE r.seq = sink.seq \
             AND r.entry_hash = sink.entry_hash AND r.reason = 'changed_opt')",
    )
    .bind(seqs)
    .bind(hashes)
    .fetch_all(&mut *tx)
    .await?;
    Ok(missing.into_iter().collect())
}

/// The refused entries a person accepted in the safe mode `mode`.
pub(crate) async fn accepted(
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
/// it: one of the keys `named`, an entry of the store's own journal, superseded or
/// not, or an `erase` event that waits for the journal.
async fn in_use(tx: &mut PgConnection, named: &[Uuid]) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM subject_key WHERE key_id = ANY($1) \
         OR key_id IN (SELECT key_id FROM erase_event_pending) \
         OR key_id::text IN (SELECT body ->> 'key_id' FROM ( \
           SELECT convert_from(entry, 'UTF8')::jsonb -> 'entry' AS body FROM journal_outbox \
           WHERE signing_role IN ('application', 'privacy')) own WHERE body ->> 'type' = ANY($2))",
    )
    .bind(named)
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

/// What a reading of the whole sink left in the store.
struct Reading {
    /// The digest of the sink's last record, `None` for an empty sink.
    last: Option<[u8; 32]>,
    /// The sink's highest journal entry.
    highest: Option<SinkHead>,
    /// The subject keys its erasures name.
    erased: Vec<Uuid>,
    /// Why the lift is refused, when it is.
    refusal: Option<String>,
}

/// Returns the last reading of the safe mode `mode`.
async fn reading(tx: &mut PgConnection, mode: SafeMode) -> Result<Option<Reading>, JournalError> {
    type Row = (
        Option<Vec<u8>>,
        Option<i64>,
        Option<Vec<u8>>,
        Vec<Uuid>,
        Option<String>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT last_record, highest_seq, highest_entry, erased_keys, refusal FROM sink_reading \
         WHERE safe_mode_id = $1",
    )
    .bind(mode.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((last, seq, entry, erased, refusal)) = row else {
        return Ok(None);
    };
    let highest = seq
        .zip(entry)
        .map(|(seq, entry)| hash32(&entry).map(|entry_hash| SinkHead { seq, entry_hash }))
        .transpose()?;
    Ok(Some(Reading {
        last: last.as_deref().map(hash32).transpose()?,
        highest,
        erased,
        refusal,
    }))
}

/// Leaves `read` as the last reading of the safe mode `mode`.
async fn leave(tx: &mut PgConnection, mode: SafeMode, read: &Reading) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO sink_reading (safe_mode_id, last_record, highest_seq, highest_entry, \
         erased_keys, refusal) VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (safe_mode_id) DO UPDATE SET last_record = EXCLUDED.last_record, \
         highest_seq = EXCLUDED.highest_seq, highest_entry = EXCLUDED.highest_entry, \
         erased_keys = EXCLUDED.erased_keys, refusal = EXCLUDED.refusal, \
         read_at = EXCLUDED.read_at",
    )
    .bind(mode.id)
    .bind(read.last.as_ref().map(<[u8; 32]>::as_slice))
    .bind(read.highest.map(|highest| highest.seq))
    .bind(
        read.highest
            .as_ref()
            .map(|highest| highest.entry_hash.as_slice()),
    )
    .bind(&read.erased)
    .bind(read.refusal.as_deref())
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Returns the digest of `last`, the sink's last record.
fn digest(last: Option<&Record>) -> Result<Option<[u8; 32]>, JournalError> {
    last.map(|record| {
        let line = record.to_line().map_err(JournalError::Frame)?;
        Ok(Sha256::digest(line).into())
    })
    .transpose()
}

/// Takes the sink lock inside `tx`.
async fn lock(tx: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SINK_LOCK)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// Reads `sink` whole for the safe mode in effect and leaves in the store
/// what it read, for [`lift_safe_mode`].
///
/// A sink that was read to its last record already is not read again, unless
/// that reading refused the lift.
///
/// # Errors
///
/// Returns what of the rule of this module does not hold: [`LiftError::Lost`],
/// [`LiftError::Fork`], [`LiftError::Chain`], [`LiftError::UnknownKey`],
/// [`LiftError::NotInForce`], or
/// [`JournalError::HeadsMissing`] while the store lacks a chain head of the
/// newest head the sink holds. Each is left in the store too, and the lift
/// names it. Nothing is left with [`JournalError::SafeMode`] outside safe
/// mode, [`JournalError::ReplayPending`] before the replay window is
/// replayed, [`JournalError::EpochPending`] while a safe mode entered on a
/// restore has no restore epoch, [`LiftError::Unread`] when another process
/// published during the read, and [`LiftError::Sink`] when the sink cannot be
/// read.
pub async fn read_sink(pool: &PgPool, sink: &Sink, keys: &Keyring) -> Result<(), LiftError> {
    let mut tx = pool.begin().await?;
    let mode = safe_mode(&mut tx).await?.ok_or(JournalError::SafeMode)?;
    if let Some(read) = reading(&mut tx, mode).await?
        && read.refusal.is_none()
        && read.last == digest(sink.last().await?.as_ref())?
    {
        return Ok(());
    }
    tx.commit().await?;
    let records = sink.records().await?;
    let last = digest(records.records.last())?;
    let mut tx = pool.begin().await?;
    lock(&mut tx).await?;
    if digest(sink.last().await?.as_ref())? != last {
        return Err(LiftError::Unread);
    }
    let mode = safe_mode(&mut tx).await?.ok_or(JournalError::SafeMode)?;
    let found = whole(&mut tx, mode, &records, keys).await;
    let (erased, refused) = match found {
        Ok(named) => (named.iter().map(|erasure| erasure.key_id).collect(), None),
        Err(refused) if refused.is_of_the_sink() => (Vec::new(), Some(refused)),
        Err(error) => return Err(error),
    };
    let highest = records
        .journal()
        .max_by_key(|journal| journal.seq)
        .map(|journal| SinkHead {
            seq: journal.seq,
            entry_hash: journal.entry_hash,
        });
    let read = Reading {
        last,
        highest,
        erased,
        refusal: refused.as_ref().map(ToString::to_string),
    };
    leave(&mut tx, mode, &read).await?;
    tx.commit().await?;
    refused.map_or(Ok(()), Err)
}

/// The refusal of a sink whose chain is `broken`.
async fn refusal(
    tx: &mut PgConnection,
    records: &Records,
    broken: ChainError,
) -> Result<LiftError, sqlx::Error> {
    if let ChainError::Refused {
        seq,
        refusal: Refusal::UnknownKey,
    } = broken
        && let Some(entry) = records.journal().find(|entry| entry.seq == seq)
    {
        return Ok(UnknownKey::at(tx, entry, records.journal()).await?.into());
    }
    Ok(LiftError::Chain(broken))
}

/// Holds the store against `records`, the whole sink, and returns the
/// erasures the sink names.
async fn whole(
    tx: &mut PgConnection,
    mode: SafeMode,
    records: &Records,
    keys: &Keyring,
) -> Result<Vec<Named>, LiftError> {
    let stands = stands(&mut *tx, &records.records).await?;
    if let Stands::Lost(published) = stands {
        return Err(LiftError::Lost { published });
    }
    if let Some(newest) = records.heads().last()
        && let Some(restore) = check::published_heads(&mut *tx, newest).await?.restore()
    {
        return Err(JournalError::HeadsMissing(restore).into());
    }
    let accepted = accepted(&mut *tx, mode).await?;
    if !replayed(&mut *tx, mode).await? {
        // The replay goes past an entry it refuses, yet stops at one under an unknown key and at a hole.
        let walked = walk(
            &records.records,
            keys,
            |record, refusal| {
                refusal != Refusal::UnknownKey
                    || accepted.contains(&(record.seq, record.entry_hash))
            },
            |_, _| Ok(()),
        );
        return Err(match walked {
            Err(broken) if broken != ChainError::Empty => refusal(tx, records, broken).await?,
            _ => JournalError::ReplayPending.into(),
        });
    }
    if let Stands::Fork(seq) = stands {
        return Err(LiftError::Fork(seq));
    }
    if !epoch_written(&mut *tx, mode).await? {
        return Err(JournalError::EpochPending.into());
    }
    let named = match erasures(&records.records, keys, &accepted) {
        Ok(named) => named,
        Err(broken) => return Err(refusal(tx, records, broken).await?),
    };
    let entries: Vec<(i64, [u8; 32])> = records
        .journal()
        .map(|journal| (journal.seq, journal.entry_hash))
        .filter(|entry| !accepted.contains(entry))
        .collect();
    match not_held(&mut *tx, &entries).await?.first() {
        Some(seq) => Err(LiftError::NotInForce(*seq)),
        None => Ok(named),
    }
}

/// Lifts safe mode in a transaction of its own, for `lifter`, under the
/// rule of this module.
///
/// Of the sink it reads the last record alone: what [`read_sink`] left in
/// the store says the rest.
///
/// # Errors
///
/// Returns [`LiftError::Unread`] while no reading reaches the sink's last
/// record or a publisher holds the sink, [`LiftError::Refused`] for the
/// reason that reading found, [`LiftError::Lost`] or [`LiftError::Fork`] when
/// the store stands otherwise against the sink since, [`LiftError::Erasures`]
/// while an erasure is not in force, [`LiftError::Sink`] when the sink cannot
/// be read, and in [`LiftError::Journal`]: [`JournalError::SafeMode`] outside
/// safe mode, [`JournalError::ReplayPending`] before the replay window is
/// replayed, [`JournalError::EpochPending`] while a safe mode entered on a
/// restore has no restore epoch, and another [`JournalError`] as [`append`]
/// does.
pub async fn lift_safe_mode(
    pool: &PgPool,
    sink: &Sink,
    signer: &dyn JournalSigner,
    lifter: &str,
) -> Result<Lifted, LiftError> {
    let mut tx = pool.begin().await?;
    let mode = safe_mode(&mut tx).await?.ok_or(JournalError::SafeMode)?;
    // NOTE: no specification governs this: our own design; a publisher that holds the lock moves the sink, so there is nothing to wait for within a request.
    let free: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(SINK_LOCK)
        .fetch_one(&mut *tx)
        .await?;
    if !free {
        return Err(LiftError::Unread);
    }
    let last = digest(sink.last().await?.as_ref())?;
    let read = reading(&mut tx, mode)
        .await?
        .filter(|read| read.last == last);
    if let Some(refusal) = read.as_ref().and_then(|read| read.refusal.clone()) {
        return Err(LiftError::Refused(refusal));
    }
    if !replayed(&mut tx, mode).await? {
        return Err(JournalError::ReplayPending.into());
    }
    if !epoch_written(&mut tx, mode).await? {
        return Err(JournalError::EpochPending.into());
    }
    let Reading {
        highest, erased, ..
    } = read.ok_or(LiftError::Unread)?;
    match follows(&mut tx, highest).await? {
        Stands::Whole => {}
        Stands::Lost(published) => return Err(LiftError::Lost { published }),
        Stands::Fork(seq) => return Err(LiftError::Fork(seq)),
    }
    let waiting = in_use(&mut tx, &erased).await?;
    if waiting > 0 {
        return Err(LiftError::Erasures(waiting));
    }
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
