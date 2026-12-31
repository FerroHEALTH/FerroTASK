// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask journal accept-gap` (`docs/architecture.md` sections 8.5 and
//! 25.1), the one way past the rule of [`crate::journal::lift`].
//!
//! The signer role runs it when the sink is lost or an older copy, or holds an
//! entry that does not verify.
//!
//! Nothing then says which erasures were made. The command says from when,
//! and which entries do not verify; with a name and a reason a person accepts
//! that. The acceptance is a journal entry in safe mode, and it counts for
//! that safe mode alone, so a later restore asks again. After it the journal
//! begins again in a sink that lacks entries, with those the store still
//! holds, leaving out each segment whose retention has run. An entry a
//! replay refused is not among them, and no chain goes over its place: the
//! acceptance names it, and an empty sink begins above it, at the first
//! segment anchor there or at a new one with the state checkpoint after it. The entry is
//! committed first, so a journal is never begun again without it. The name is
//! what was typed: nothing verifies it. No specification governs this: our
//! own design, after `ferroehr recovery accept-gap`.

use serde_json::value::RawValue;
use sqlx::{PgConnection, PgPool};

use crate::clock;
use crate::journal::lift::{Stands, not_held, stands};
use crate::journal::publish::{PublishError, Published, SegmentPolicy, publish, put};
use crate::journal::replay::{Keyring, Refusal};
use crate::journal::safe_mode::{EnteredBy, enter, safe_mode};
use crate::journal::segment::{ChainError, begin_again, walk};
use crate::journal::{
    EntryType, Frame, JournalError, JournalSigner, SigningRole, SinkHead, SinkView, append, hash32,
    head, read_head,
};
use crate::signed_time::{NotSignedTime, SignedTime};
use crate::sink::record::{JournalRecord, Record, SegmentRecord};
use crate::sink::{SINK_LOCK, Sink};

/// What no journal can say of the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    /// What the sink lacks, `None` when it holds every published entry.
    pub lost: Option<Lost>,
    /// The sink's highest entry, `None` for an empty sink.
    pub sink: Option<SinkHead>,
    /// The sink's entries that do not verify, or whose change is not in force
    /// because a replay refused them, in order.
    pub refused: Vec<Unverified>,
    /// The entries below the newest one that a replay refused, which neither
    /// the store nor the sink holds, in order.
    pub missing: Vec<Missing>,
}

/// The entries a sink lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lost {
    /// The newest entry the store published and the sink lacks.
    pub published: i64,
    /// When that entry was made: nothing says what was erased from then on.
    pub silent_from: SignedTime,
}

/// An entry a replay refused, so the store holds its hash alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// Its sequence.
    pub seq: i64,
    /// Its hash.
    pub entry_hash: [u8; 32],
    /// Why the replay refused it, as `journal_refused` names it.
    pub reason: String,
}

/// A sink entry that does not verify, or that is not in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unverified {
    /// Its sequence.
    pub seq: i64,
    /// Its hash.
    pub entry_hash: [u8; 32],
    /// Why it does not verify, or [`Refusal::NotInForce`].
    pub refusal: Refusal,
    /// The type it claims, `None` when it does not read.
    pub claims: Option<EntryType>,
}

/// What an acceptance did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    /// The acceptance's own entry.
    pub entry: i64,
    /// The entries the journal began again with.
    pub begun_with: usize,
    /// The publisher run after it, which appends the acceptance.
    pub published: Published,
}

/// A gap that is not accepted.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GapError {
    /// The key is not the signer's journal key.
    #[error("journal accept-gap signs under the signer journal key")]
    NotSigner,
    /// No one is named.
    #[error("a gap is accepted by name")]
    NoName,
    /// No reason is given.
    #[error("a gap is accepted with a reason")]
    NoReason,
    /// The sink holds every entry the store published, and each verifies.
    #[error(
        "the sink holds every entry this store published, and each verifies, so no gap is accepted"
    )]
    NoGap,
    /// An entry is missing inside the journal of the sink.
    #[error(
        "the journal in the sink is broken: {0}; put a whole copy or an empty sink in its place"
    )]
    Broken(#[source] ChainError),
    /// The sink's highest entry is not the one the store holds there.
    #[error("the sink holds another entry at {0} than this store: that is a fork, no gap")]
    Fork(i64),
    /// The store lacks an entry an older copy of the sink lacks too, so its
    /// journal cannot go on in the copy.
    #[error(
        "neither the sink nor this store holds entry {0}, so the journal cannot go on in this \
         older copy; keep the copy, name an empty sink in its place and accept the gap there"
    )]
    Hole(i64),
    /// The store itself lacks an entry below its newest that no replay
    /// refused, as after a journal lost during its replay.
    #[error(
        "this store lacks an entry below its newest one, so no journal can begin with it; \
         restore the backup once more and accept the gap before the server starts"
    )]
    Incomplete,
    /// The journal could not be read or refused the entry.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The sink refused a read or an append.
    #[error(transparent)]
    Publish(#[from] PublishError),
}

impl From<sqlx::Error> for GapError {
    fn from(error: sqlx::Error) -> Self {
        Self::Journal(error.into())
    }
}

impl From<NotSignedTime> for GapError {
    fn from(error: NotSignedTime) -> Self {
        Self::Publish(error.into())
    }
}

/// The acceptance as a journal entry.
#[derive(serde::Serialize)]
struct GapEntry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    accepted_by: &'a str,
    reason: &'a str,
    silent_from: Option<SignedTime>,
    published: Option<i64>,
    sink_highest: Option<i64>,
    begins_at: Option<i64>,
    refused: Vec<RefusedEntry>,
    missing: Vec<MissingEntry>,
}

/// An entry the acceptance names.
#[derive(serde::Serialize)]
struct RefusedEntry {
    seq: i64,
    entry_hash: String,
    refusal: &'static str,
    claims: Option<&'static str>,
}

/// An entry neither side holds, as the acceptance names it.
#[derive(serde::Serialize)]
struct MissingEntry {
    seq: i64,
    entry_hash: String,
    refusal: String,
}

/// The member of a frame that says when its change was made.
#[derive(serde::Deserialize)]
struct Made {
    made_at: SignedTime,
}

/// The member of a segment anchor that says when its segment expires.
#[derive(serde::Deserialize)]
struct Expiry {
    retain_until: SignedTime,
}

/// Returns when the entry of `record` was made.
fn made_at(record: &JournalRecord) -> Result<SignedTime, JournalError> {
    let made: Made = serde_json::from_slice(&record.entry).map_err(JournalError::Frame)?;
    Ok(made.made_at)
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

/// Returns the live entries of the store in sequence order.
async fn live(tx: &mut PgConnection) -> Result<Vec<JournalRecord>, JournalError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT seq, prev_hash, entry, signature, entry_hash, key_id, signature_algorithm, \
         hash_algorithm FROM journal_outbox WHERE superseded_by IS NULL ORDER BY seq",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for (seq, prev, entry, signature, entry_hash, key_id, signature_algorithm, hash_algorithm) in
        rows
    {
        entries.push(JournalRecord {
            seq,
            prev_hash: prev.as_deref().map(hash32).transpose()?,
            entry_hash: hash32(&entry_hash)?,
            entry,
            signature,
            key_id: hash32(&key_id)?,
            signature_algorithm,
            hash_algorithm,
        });
    }
    Ok(entries)
}

/// Reads, inside `tx`, what the store published that `records`, the sink's,
/// lack.
async fn lost(
    tx: &mut PgConnection,
    records: &[Record],
    entries: &[JournalRecord],
) -> Result<Option<Lost>, GapError> {
    let published = match stands(&mut *tx, records).await? {
        Stands::Whole => return Ok(None),
        Stands::Fork(seq) => return Err(GapError::Fork(seq)),
        Stands::Lost(published) => published,
    };
    let newest = entries
        .iter()
        .find(|entry| entry.seq == published)
        .ok_or(GapError::Incomplete)?;
    Ok(Some(Lost {
        published,
        silent_from: made_at(newest)?,
    }))
}

/// Returns the sequences below the newest of `entries`, the store's, that
/// the store does not hold.
fn holes(entries: &[JournalRecord]) -> Vec<i64> {
    let mut expected = 1_i64;
    let mut holes = Vec::new();
    for entry in entries {
        holes.extend(expected..entry.seq);
        expected = entry.seq.saturating_add(1);
    }
    holes
}

/// Names each of `holes` that the sink, which ends at `held`, lacks too,
/// from the refusal a replay recorded there.
async fn missing(
    tx: &mut PgConnection,
    holes: &[i64],
    held: Option<SinkHead>,
) -> Result<Vec<Missing>, GapError> {
    let above: Vec<i64> = holes
        .iter()
        .copied()
        .filter(|hole| held.is_none_or(|held| *hole > held.seq))
        .collect();
    let rows: Vec<(i64, Vec<u8>, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (seq) seq, entry_hash, reason FROM journal_refused \
         WHERE seq = ANY($1) AND entry_hash IS NOT NULL ORDER BY seq, safe_mode_id DESC",
    )
    .bind(&above)
    .fetch_all(&mut *tx)
    .await?;
    if rows.len() != above.len() {
        return Err(GapError::Incomplete);
    }
    if let (Some(hole), Some(_)) = (above.first(), held) {
        return Err(GapError::Hole(*hole));
    }
    rows.into_iter()
        .map(|(seq, entry_hash, reason)| {
            Ok(Missing {
                seq,
                entry_hash: hash32(&entry_hash)?,
                reason,
            })
        })
        .collect()
}

/// Returns those of `verified`, entries of the sink, whose change is not in
/// force: a replay refused it, or it stands above the replay window of the
/// safe mode in effect, as after a restore to a moment inside that safe mode.
/// What a replay still owes is left out.
async fn not_in_force(
    tx: &mut PgConnection,
    verified: Vec<Unverified>,
) -> Result<Vec<Unverified>, GapError> {
    let entries: Vec<(i64, [u8; 32])> = verified
        .iter()
        .map(|entry| (entry.seq, entry.entry_hash))
        .collect();
    let mut held_nowhere = not_held(&mut *tx, &entries).await?;
    let (replay_owes, window_end) = match safe_mode(&mut *tx).await? {
        Some(mode) => (mode.window_store_seq, mode.window_sink_seq),
        None => (read_head(&mut *tx).await?.seq, i64::MAX),
    };
    let refused: Vec<i64> =
        sqlx::query_scalar("SELECT DISTINCT seq FROM journal_refused WHERE seq > $1")
            .bind(replay_owes)
            .fetch_all(&mut *tx)
            .await?;
    held_nowhere.retain(|seq| *seq <= replay_owes || *seq > window_end || refused.contains(seq));
    Ok(verified
        .into_iter()
        .filter(|entry| held_nowhere.contains(&entry.seq))
        .collect())
}

/// Returns the entries of `records` that do not verify under `keys`, and
/// those that do, each as an acceptance would name it.
fn walked(
    records: &[Record],
    keys: &Keyring,
) -> Result<(Vec<Unverified>, Vec<Unverified>), GapError> {
    let mut refused = Vec::new();
    let mut verified = Vec::new();
    let walked = walk(
        records,
        keys,
        |record, refusal| {
            let claims = serde_json::from_slice::<Frame<'_>>(&record.entry)
                .ok()
                .and_then(|frame| EntryType::of(frame.entry).ok());
            refused.push(Unverified {
                seq: record.seq,
                entry_hash: record.entry_hash,
                refusal,
                claims,
            });
            true
        },
        |record, entry| {
            verified.push(Unverified {
                seq: record.seq,
                entry_hash: record.entry_hash,
                refusal: Refusal::NotInForce,
                claims: Some(entry.kind),
            });
            Ok(())
        },
    );
    match walked {
        Ok(_) | Err(ChainError::Empty) => Ok((refused, verified)),
        Err(broken) => Err(GapError::Broken(broken)),
    }
}

/// Reads the gap inside `tx`, which it makes hold the sink lock, so no
/// publisher writes between the two reads, and with it the store's live
/// entries.
async fn read(
    tx: &mut PgConnection,
    sink: &Sink,
    keys: &Keyring,
) -> Result<(Gap, Vec<JournalRecord>), GapError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SINK_LOCK)
        .execute(&mut *tx)
        .await?;
    let records = sink.records().await.map_err(PublishError::from)?.records;
    let entries = live(&mut *tx).await?;
    let sink = highest(&records);
    let lost = lost(&mut *tx, &records, &entries).await?;
    let missing = if lost.is_some() {
        missing(&mut *tx, &holes(&entries), sink).await?
    } else {
        Vec::new()
    };
    let (mut refused, verified) = walked(&records, keys)?;
    refused.extend(not_in_force(&mut *tx, verified).await?);
    refused.sort_by_key(|entry| entry.seq);
    if lost.is_none() && refused.is_empty() {
        return Err(GapError::NoGap);
    }
    let gap = Gap {
        lost,
        sink,
        refused,
        missing,
    };
    Ok((gap, entries))
}

/// Reads what the journal in `sink` cannot say of the store at `pool`, and
/// changes nothing.
///
/// # Errors
///
/// Returns [`GapError::NoGap`] when the sink holds every entry the store
/// published, and each verifies under `keys` and is in force, [`GapError::Fork`],
/// [`GapError::Hole`], [`GapError::Incomplete`] or [`GapError::Broken`] when no journal can go on
/// from there, and another [`GapError`] when the store or the sink refuses.
pub async fn find_gap(pool: &PgPool, sink: &Sink, keys: &Keyring) -> Result<Gap, GapError> {
    let mut tx = pool.begin().await?;
    Ok(read(&mut tx, sink, keys).await?.0)
}

/// Returns the highest journal entry of `records`.
fn highest(records: &[Record]) -> Option<SinkHead> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Journal(journal) => Some(SinkHead {
                seq: journal.seq,
                entry_hash: journal.entry_hash,
            }),
            Record::Head(_) | Record::Segment(_) => None,
        })
        .max_by_key(|head| head.seq)
}

/// Returns the journal entry by which the named person accepts `found`, and
/// after which the journal begins again at `begins_at`.
fn acceptance(
    found: &Gap,
    begins_at: Option<i64>,
    (accepted_by, reason): (&str, &str),
) -> Result<Box<RawValue>, JournalError> {
    serde_json::value::to_raw_value(&GapEntry {
        kind: EntryType::GapAccepted.name(),
        accepted_by,
        reason,
        silent_from: found.lost.map(|lost| lost.silent_from),
        published: found.lost.map(|lost| lost.published),
        sink_highest: found.sink.map(|sink| sink.seq),
        begins_at,
        refused: found
            .refused
            .iter()
            .map(|entry| RefusedEntry {
                seq: entry.seq,
                entry_hash: hex::encode(entry.entry_hash),
                refusal: entry.refusal.name(),
                claims: entry.claims.map(EntryType::name),
            })
            .collect(),
        missing: found
            .missing
            .iter()
            .map(|entry| MissingEntry {
                seq: entry.seq,
                entry_hash: hex::encode(entry.entry_hash),
                refusal: entry.reason.clone(),
            })
            .collect(),
    })
    .map_err(JournalError::Frame)
}

/// Accepts, for `accepted_by` and with `reason`, the gap between the store at
/// `pool` and `sink`, and begins the journal again when the sink lacks
/// entries.
///
/// The acceptance is an entry under `signer`, the signer journal key. It
/// enters safe mode when the store is not in it, so the lift, with the
/// restore epoch it asks for, still follows.
///
/// # Errors
///
/// As [`find_gap`], and [`GapError::NotSigner`] for another key and
/// [`GapError::NoName`] or [`GapError::NoReason`] for an empty name or
/// reason; nothing is then stored. A sink
/// that refuses after the commit leaves the gap open, and the command is
/// run again.
pub async fn accept_gap(
    pool: &PgPool,
    sink: &Sink,
    keys: &Keyring,
    signer: &dyn JournalSigner,
    policy: SegmentPolicy,
    (accepted_by, reason): (&str, &str),
) -> Result<Accepted, GapError> {
    if signer.role() != SigningRole::Signer {
        return Err(GapError::NotSigner);
    }
    if accepted_by.trim().is_empty() {
        return Err(GapError::NoName);
    }
    if reason.trim().is_empty() {
        return Err(GapError::NoReason);
    }
    let mut tx = pool.begin().await?;
    let (found, entries) = read(&mut tx, sink, keys).await?;
    let begins_at = match (found.lost, found.sink) {
        (None, _) => None,
        (Some(_), Some(sink)) => Some(sink.seq.saturating_add(1)),
        (Some(_), None) => {
            let now = SignedTime::try_from(clock::now(&mut *tx).await?)?;
            let from = match opens_at(&entries, policy, now)? {
                Some(held) => held,
                None => begin_again(&mut tx, signer, policy).await?,
            };
            leave_out(&mut tx, from).await?;
            Some(from)
        }
    };
    let entry = acceptance(&found, begins_at, (accepted_by, reason))?;
    let head = head(&mut tx).await?;
    let appended = if safe_mode(&mut tx).await?.is_some() {
        let view = SinkView {
            highest: found.sink,
            writable: true,
        };
        append(&mut tx, signer, &entry, view).await?
    } else {
        enter(
            &mut tx,
            signer,
            &head,
            found.sink,
            &entry,
            EnteredBy::AcceptedGap,
        )
        .await?
    };
    tx.commit().await?;
    tracing::warn!(
        entry = appended.seq,
        lost = found.lost.is_some(),
        refused = found.refused.len(),
        missing = found.missing.len(),
        "a gap of the journal is accepted: nothing says what was erased in it"
    );
    let begun_with = begin(pool, sink, policy).await?;
    Ok(Accepted {
        entry: appended.seq,
        begun_with,
        published: publish(pool, sink, policy).await?,
    })
}

/// Marks the live entries below `from` that never reached the lost sink as
/// published, so the publisher begins with `from`: the journal in the empty
/// sink has no place for them, and the state checkpoint above them restates
/// what they set.
async fn leave_out(tx: &mut PgConnection, from: i64) -> Result<(), JournalError> {
    sqlx::query(
        "UPDATE journal_outbox SET published_at = clock_timestamp() \
         WHERE seq < $1 AND published_at IS NULL AND superseded_by IS NULL",
    )
    .bind(from)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Appends to `sink`, under the sink lock, the entries the store published
/// that it lacks, and the segment anchor it begins with, and returns how
/// many.
async fn begin(pool: &PgPool, sink: &Sink, policy: SegmentPolicy) -> Result<usize, GapError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SINK_LOCK)
        .execute(&mut *tx)
        .await?;
    let records = sink.records().await.map_err(PublishError::from)?.records;
    let held = highest(&records);
    let entries = live(&mut tx).await?;
    let Some(Lost { published, .. }) = lost(&mut tx, &records, &entries).await? else {
        return Ok(0);
    };
    let now = SignedTime::try_from(clock::now(&mut *tx).await?)?;
    let from = if let Some(held) = held {
        held.seq.saturating_add(1)
    } else {
        let from = opens_at(&entries, policy, now)?.ok_or(GapError::Incomplete)?;
        if from == 1 {
            open(sink, &entries, policy, now).await?;
        }
        from
    };
    let mut begun = 0_usize;
    for entry in entries
        .iter()
        .filter(|entry| entry.seq == from || (entry.seq > from && entry.seq <= published))
    {
        put(sink, entry, policy, &mut tx).await?;
        begun = begun.saturating_add(1);
    }
    tx.commit().await?;
    Ok(begun)
}

/// Returns the sequence an empty sink begins with, given the live `entries`
/// of the store: the first of the oldest segment whose retention has not run
/// at `now`, or of the newest segment. A segment counts only when the store
/// holds every entry from its first on; `None` when there is none.
fn opens_at(
    entries: &[JournalRecord],
    policy: SegmentPolicy,
    now: SignedTime,
) -> Result<Option<i64>, GapError> {
    let above = holes(entries).last().copied().unwrap_or(0);
    let mut open: Option<(i64, SignedTime)> = None;
    for entry in entries.iter().filter(|entry| entry.seq > above) {
        let frame: Frame<'_> = serde_json::from_slice(&entry.entry).map_err(JournalError::Frame)?;
        let until = if EntryType::of(frame.entry)? == EntryType::SegmentAnchor {
            let expiry: Expiry =
                serde_json::from_str(frame.entry.get()).map_err(JournalError::Frame)?;
            expiry.retain_until
        } else if entry.seq == 1 {
            policy.retain_until(frame.made_at)?
        } else {
            continue;
        };
        open = match open {
            Some((from, held_until)) if !past(held_until, now) => Some((from, held_until)),
            _ => Some((entry.seq, until)),
        };
    }
    Ok(open.map(|(from, _)| from))
}

/// Whether `until` has passed at `now`.
fn past(until: SignedTime, now: SignedTime) -> bool {
    until.timestamp() <= now.timestamp()
}

/// Opens the first segment of the empty `sink` for a journal that begins
/// with entry 1, the first of `entries`; a segment anchor opens its own.
async fn open(
    sink: &Sink,
    entries: &[JournalRecord],
    policy: SegmentPolicy,
    now: SignedTime,
) -> Result<(), GapError> {
    let made = entries
        .first()
        .map(made_at)
        .transpose()?
        .ok_or(GapError::Incomplete)?;
    let opened_at = if past(policy.retain_until(made)?, now) {
        now
    } else {
        made
    };
    sink.open_segment(SegmentRecord {
        opened_at,
        retain_until: policy.retain_until(opened_at)?,
    })
    .await
    .map_err(PublishError::from)?;
    Ok(())
}
