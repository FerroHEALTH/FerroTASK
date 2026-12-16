// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `ferrotask restore-anchor` and `restore-anchor --lost-instances`, run by
//! the signer role after every restore (`docs/architecture.md` sections
//! 8.5 and 25.1, step 1).
//!
//! The epoch names the newest published checkpoint the restored store still
//! holds, supersedes every published head after it that the store lacks,
//! signs the restored chain heads under their RFC 6962 Merkle root and the
//! lost window from the restore point to the restore, and chains to the
//! newest published head. Its journal entry, under the signer journal key,
//! enters safe mode when the store is not in it yet, with the replay window
//! of the store's `journal_head` and the sink's highest entry, so the
//! server starts in safe mode. The lost-instance record lists the instances
//! the recovery found lost, sorted, with the root over their ids, and
//! chains to the epoch. Each record is signed by the anchor key, committed
//! with its journal entry, and then published. No specification governs
//! this: our own design.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::anchor::{
    self, AnchorError, HASH_ALGORITHM, HeadId, Leaf, RecordSigner, SIGNATURE_ALGORITHM,
    SIGNER_LOCK, leaves_root,
};
use crate::journal::publish::{PublishError, Published, SegmentPolicy, publish};
use crate::journal::safe_mode::{EnteredBy, Window};
use crate::journal::{
    self, EntryType, JournalError, JournalSigner, SigningRole, SinkHead, SinkView,
};
use crate::merkle;
use crate::signed_time::SignedTime;
use crate::sink::record::{HeadKind, HeadRecord};
use crate::sink::{Sink, SinkError};

/// The signed fields of a restore epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpochFields {
    /// When the epoch was signed.
    pub signed_at: SignedTime,
    /// The restore point: the newest instant the restored store holds.
    pub restore_point: SignedTime,
    /// When the restore was anchored; the lost window ends here.
    pub restored_at: SignedTime,
    /// The Merkle root over the restored chain heads.
    pub restored_root: String,
    /// The root of the newest published checkpoint the store still holds.
    pub behind_root: Option<String>,
    /// The roots of the published heads after it that the store lacks, in
    /// sink order.
    pub superseded_roots: Vec<String>,
    /// The root of the newest published head.
    pub previous_head: String,
    /// The algorithm of every root.
    pub hash_algorithm: String,
}

/// The signed fields of a lost-instance record, which chains to the newest
/// head, its epoch unless a checkpoint was signed between them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LostFields {
    /// When the record was signed.
    pub signed_at: SignedTime,
    /// The lost instances, sorted, as UUIDs in their text form.
    pub lost_instances: Vec<String>,
    /// The Merkle root over the lost instance ids, 16 bytes each.
    pub merkle_root: String,
    /// The root of the head the record follows.
    pub previous_head: String,
    /// The algorithm of every root.
    pub hash_algorithm: String,
}

/// The fields a restore record's signature covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RestoreFrame {
    /// A restore epoch.
    RestoreEpoch(EpochFields),
    /// A restore epoch's lost-instance record.
    LostInstances(LostFields),
}

impl RestoreFrame {
    /// Returns the bytes the signature covers.
    ///
    /// # Errors
    ///
    /// Returns the serialisation failure, which these fields never meet.
    pub fn bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// Returns when the record was signed.
    #[must_use]
    pub const fn signed_at(&self) -> SignedTime {
        match self {
            Self::RestoreEpoch(fields) => fields.signed_at,
            Self::LostInstances(fields) => fields.signed_at,
        }
    }

    /// Returns the record's root, lower-case hexadecimal.
    #[must_use]
    pub fn root(&self) -> &str {
        match self {
            Self::RestoreEpoch(fields) => &fields.restored_root,
            Self::LostInstances(fields) => &fields.merkle_root,
        }
    }

    /// Returns the root the record chains to, lower-case hexadecimal.
    #[must_use]
    pub fn previous_head(&self) -> &str {
        match self {
            Self::RestoreEpoch(fields) => &fields.previous_head,
            Self::LostInstances(fields) => &fields.previous_head,
        }
    }

    /// Returns the algorithm of the record's roots.
    #[must_use]
    pub fn hash_algorithm(&self) -> &str {
        match self {
            Self::RestoreEpoch(fields) => &fields.hash_algorithm,
            Self::LostInstances(fields) => &fields.hash_algorithm,
        }
    }
}

/// A restore record as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEpoch {
    /// Its id.
    pub epoch_id: i64,
    /// The signed fields.
    pub frame: RestoreFrame,
    /// The restored chain heads, sorted by instance id; empty for a
    /// lost-instance record.
    pub leaves: Vec<Leaf>,
    /// The signing key's fingerprint.
    pub key_id: Vec<u8>,
    /// The signature packet.
    pub signature: Vec<u8>,
    /// The signature's algorithm id.
    pub signature_algorithm: String,
    /// Whether it is published.
    pub published: bool,
}

impl StoredEpoch {
    /// Returns the head record the sink holds for it.
    ///
    /// # Errors
    ///
    /// Returns [`AnchorError::Frame`] when the frame does not serialise and
    /// [`AnchorError::Range`] for a stored root or key id of the wrong
    /// length.
    pub fn record(&self) -> Result<HeadRecord, AnchorError> {
        Ok(HeadRecord {
            head_kind: HeadKind::RestoreEpoch,
            frame: self.frame.bytes().map_err(AnchorError::Frame)?,
            signature: self.signature.clone(),
            key_id: self
                .key_id
                .as_slice()
                .try_into()
                .map_err(|_not_32| AnchorError::Range { what: "key id" })?,
            signature_algorithm: self.signature_algorithm.clone(),
            hash_algorithm: self.frame.hash_algorithm().to_owned(),
            merkle_root: root_bytes(self.frame.root())?,
        })
    }

    /// Returns whether this is an epoch, not a lost-instance record.
    #[must_use]
    pub const fn is_epoch(&self) -> bool {
        matches!(self.frame, RestoreFrame::RestoreEpoch(_))
    }
}

/// Returns the 32 bytes of the hexadecimal root `text`.
fn root_bytes(text: &str) -> Result<[u8; 32], AnchorError> {
    let mut root = [0_u8; 32];
    hex::decode_to_slice(text, &mut root).map_err(|_not_hex| AnchorError::Range {
        what: "merkle root",
    })?;
    Ok(root)
}

/// Returns the Merkle root over `instances`, each leaf the instance id's 16
/// bytes, in their order.
#[must_use]
pub fn instances_root(instances: &[Uuid]) -> [u8; 32] {
    let leaves: Vec<[u8; 16]> = instances.iter().map(|id| *id.as_bytes()).collect();
    merkle::root(&leaves)
}

/// The columns of a stored restore record.
type EpochRow = (
    i64,
    String,
    i64,
    Option<i64>,
    Option<i64>,
    Option<sqlx::types::Json<Vec<Leaf>>>,
    Option<Vec<u8>>,
    Option<Vec<Vec<u8>>>,
    Option<Vec<Uuid>>,
    Vec<u8>,
    Vec<u8>,
    String,
    Vec<u8>,
    Vec<u8>,
    String,
    bool,
);

/// Reads every restore record the store holds, in the order they were
/// signed.
///
/// # Errors
///
/// Returns [`AnchorError::Store`] when the read fails and
/// [`AnchorError::Range`] for a record whose fields break its kind.
pub async fn epochs(connection: &mut PgConnection) -> Result<Vec<StoredEpoch>, AnchorError> {
    let rows: Vec<EpochRow> = sqlx::query_as(
        "SELECT e.epoch_id, e.record_kind, (extract(epoch FROM e.signed_at) * 1000000)::bigint, \
         (extract(epoch FROM e.restore_point) * 1000000)::bigint, \
         (extract(epoch FROM e.restored_at) * 1000000)::bigint, e.restored_leaves, c.merkle_root, \
         e.superseded_roots, e.lost_instances, e.merkle_root, e.previous_head, e.hash_algorithm, \
         e.key_id, e.signature, e.signature_algorithm, e.published_at IS NOT NULL \
         FROM restore_epoch e LEFT JOIN head_checkpoint c ON c.checkpoint_id = e.behind_checkpoint \
         ORDER BY e.signed_at, e.epoch_id",
    )
    .fetch_all(&mut *connection)
    .await?;
    rows.into_iter().map(stored).collect()
}

/// Reads one stored restore record from its columns.
fn stored(row: EpochRow) -> Result<StoredEpoch, AnchorError> {
    let (
        epoch_id,
        kind,
        signed_at,
        restore_point,
        restored_at,
        leaves,
        behind_root,
        superseded,
        lost,
        merkle_root,
        previous_head,
        hash_algorithm,
        key_id,
        signature,
        signature_algorithm,
        published,
    ) = row;
    let signed_at = anchor::stored(signed_at)?;
    let range = AnchorError::Range {
        what: "restore epoch",
    };
    let (frame, leaves) = match (
        kind.as_str(),
        restore_point,
        restored_at,
        leaves,
        superseded,
        lost,
    ) {
        ("epoch", Some(restore_point), Some(restored_at), Some(leaves), Some(superseded), None) => {
            (
                RestoreFrame::RestoreEpoch(EpochFields {
                    signed_at,
                    restore_point: anchor::stored(restore_point)?,
                    restored_at: anchor::stored(restored_at)?,
                    restored_root: hex::encode(&merkle_root),
                    behind_root: behind_root.as_deref().map(hex::encode),
                    superseded_roots: superseded.iter().map(hex::encode).collect(),
                    previous_head: hex::encode(&previous_head),
                    hash_algorithm,
                }),
                leaves.0,
            )
        }
        ("lost_instances", None, None, None, None, Some(lost)) => (
            RestoreFrame::LostInstances(LostFields {
                signed_at,
                lost_instances: lost.iter().map(|id| id.hyphenated().to_string()).collect(),
                merkle_root: hex::encode(&merkle_root),
                previous_head: hex::encode(&previous_head),
                hash_algorithm,
            }),
            Vec::new(),
        ),
        _ => return Err(range),
    };
    Ok(StoredEpoch {
        epoch_id,
        frame,
        leaves,
        key_id,
        signature,
        signature_algorithm,
        published,
    })
}

/// A restore-anchor run that failed; nothing was stored when the commit
/// failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RestoreError {
    /// The journal key is not the signer's.
    #[error("restore-anchor signs its journal entry under the signer journal key")]
    NotSigner,
    /// The sink could not be read.
    #[error("the sink could not be read")]
    Sink(#[source] SinkError),
    /// The record could not be signed, stored or published.
    #[error(transparent)]
    Anchor(#[from] AnchorError),
    /// The journal entry was refused.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// The journal entry was committed but not published; the next
    /// publisher run appends it.
    #[error(transparent)]
    Publish(#[from] PublishError),
    /// `--lost-instances` runs only in the safe mode of a restore.
    #[error("the store is not in safe mode")]
    NotInSafeMode,
    /// `--lost-instances` runs only after the epoch of the safe mode.
    #[error("the restore epoch of this safe mode is not written")]
    NoEpoch,
    /// The epoch of the safe mode already has its lost-instance record.
    #[error("the lost-instance record of this restore epoch is already signed")]
    LostInstancesSigned,
}

impl From<sqlx::Error> for RestoreError {
    fn from(error: sqlx::Error) -> Self {
        Self::Journal(JournalError::Store(error))
    }
}

/// What `restore-anchor` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// The epoch's id.
    pub epoch_id: i64,
    /// Its journal entry's sequence.
    pub journal_seq: i64,
    /// Whether its entry entered safe mode, as it does before the server.
    pub entered_safe_mode: bool,
    /// The restore point the epoch names.
    pub restore_point: Timestamp,
    /// The end of the lost window: when the restore was anchored.
    pub window_end: Timestamp,
    /// The newest published checkpoint the store still holds.
    pub behind_checkpoint: Option<i64>,
    /// How many published heads the epoch supersedes.
    pub superseded: usize,
    /// The journal publisher run after the commit.
    pub published: Published,
    /// The heads published after the commit, the epoch among them.
    pub heads: Vec<HeadId>,
}

/// The restore epoch journal entry.
#[derive(Serialize)]
struct EpochEntry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    restored_root: &'a str,
    restore_point: SignedTime,
    restored_at: SignedTime,
    superseded: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_store_seq: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_sink_seq: Option<i64>,
}

/// The lost-instance journal entry.
#[derive(Serialize)]
struct LostEntry<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    merkle_root: &'a str,
    lost: usize,
}

/// The published heads of the sink as the epoch reads them.
struct SinkHeads {
    /// The newest checkpoint the store still holds, with its stored id.
    behind: Option<(i64, [u8; 32])>,
    /// The roots of the heads after it the store lacks, in sink order.
    superseded: Vec<[u8; 32]>,
    /// The root of the newest head of any kind.
    newest: Option<[u8; 32]>,
}

/// Reads which published heads the store still holds.
async fn sink_heads(
    connection: &mut PgConnection,
    heads: &[HeadRecord],
) -> Result<SinkHeads, RestoreError> {
    let mut behind: Option<(usize, i64, [u8; 32])> = None;
    for (index, head) in heads.iter().enumerate().rev() {
        if head.head_kind != HeadKind::Checkpoint {
            continue;
        }
        let stored: Option<i64> = sqlx::query_scalar(
            "SELECT checkpoint_id FROM head_checkpoint WHERE merkle_root = $1 \
             ORDER BY checkpoint_id DESC LIMIT 1",
        )
        .bind(head.merkle_root.as_slice())
        .fetch_optional(&mut *connection)
        .await?;
        if let Some(id) = stored {
            behind = Some((index, id, head.merkle_root));
            break;
        }
    }
    let after = behind.map_or(0, |(index, ..)| index.saturating_add(1));
    let mut superseded = Vec::new();
    for head in heads.get(after..).unwrap_or_default() {
        let held: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM head_checkpoint WHERE merkle_root = $1) \
             OR EXISTS (SELECT FROM restore_epoch WHERE merkle_root = $1)",
        )
        .bind(head.merkle_root.as_slice())
        .fetch_one(&mut *connection)
        .await?;
        if !held {
            superseded.push(head.merkle_root);
        }
    }
    Ok(SinkHeads {
        behind: behind.map(|(_, id, root)| (id, root)),
        superseded,
        newest: heads.last().map(|head| head.merkle_root),
    })
}

/// Returns the newest instant the restored store holds: its restore point.
async fn restore_point(
    connection: &mut PgConnection,
    at: SignedTime,
) -> Result<SignedTime, RestoreError> {
    let newest: Option<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM max(t)) * 1000000)::bigint FROM ( \
           SELECT max(recorded_at) AS t FROM history \
           UNION ALL SELECT max(signed_at) FROM head_checkpoint \
           UNION ALL SELECT max(signed_at) FROM restore_epoch \
           UNION ALL SELECT max(recorded_at) FROM safe_mode \
           UNION ALL SELECT max(recorded_at) FROM setting) instants",
    )
    .fetch_one(&mut *connection)
    .await?;
    match newest {
        Some(newest) => Ok(anchor::stored(newest)?.min(at)),
        None => Ok(at),
    }
}

/// Returns the sink's highest journal entry.
fn highest(records: &crate::sink::Records) -> Option<SinkHead> {
    records
        .journal()
        .max_by_key(|journal| journal.seq)
        .map(|journal| SinkHead {
            seq: journal.seq,
            entry_hash: journal.entry_hash,
        })
}

/// Opens the signer's transaction: the signer lock, then the journal head
/// under the sequence lock.
async fn begin(
    pool: &PgPool,
) -> Result<(sqlx::Transaction<'static, sqlx::Postgres>, journal::Head), RestoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SIGNER_LOCK)
        .execute(&mut *tx)
        .await?;
    let head = journal::head(&mut tx).await?;
    Ok((tx, head))
}

/// An epoch row to insert.
struct NewEpoch<'a> {
    restore_point: SignedTime,
    signed_at: SignedTime,
    leaves: &'a [Leaf],
    heads: &'a SinkHeads,
    restored_root: [u8; 32],
    previous_head: &'a [u8],
    journal_entry: [u8; 32],
    fingerprint: [u8; 32],
    signature: &'a [u8],
}

/// Inserts the epoch row and returns its id.
async fn insert_epoch(tx: &mut PgConnection, epoch: &NewEpoch<'_>) -> Result<i64, RestoreError> {
    let superseded: Vec<Vec<u8>> = epoch
        .heads
        .superseded
        .iter()
        .map(|root| root.to_vec())
        .collect();
    let leaves = serde_json::to_string(epoch.leaves).map_err(AnchorError::Frame)?;
    Ok(sqlx::query_scalar(
        "INSERT INTO restore_epoch (record_kind, restore_point, restored_at, restored_leaves, \
         behind_checkpoint, superseded_roots, merkle_root, previous_head, journal_entry, key_id, \
         signature, signed_at, signature_algorithm, hash_algorithm) \
         VALUES ('epoch', 'epoch'::timestamptz + ($1::bigint::text || ' microseconds')::interval, \
         'epoch'::timestamptz + ($2::bigint::text || ' microseconds')::interval, $3::jsonb, $4, $5, \
         $6, $7, $8, $9, $10, 'epoch'::timestamptz + ($2::bigint::text || ' microseconds')::interval, \
         $11, $12) RETURNING epoch_id",
    )
    .bind(epoch.restore_point.as_microsecond())
    .bind(epoch.signed_at.as_microsecond())
    .bind(leaves)
    .bind(epoch.heads.behind.map(|(id, _)| id))
    .bind(superseded)
    .bind(epoch.restored_root.as_slice())
    .bind(epoch.previous_head)
    .bind(epoch.journal_entry.as_slice())
    .bind(epoch.fingerprint.as_slice())
    .bind(epoch.signature)
    .bind(SIGNATURE_ALGORITHM)
    .bind(HASH_ALGORITHM)
    .fetch_one(&mut *tx)
    .await?)
}

/// Writes and publishes the restore epoch of the store at `pool`.
///
/// The epoch is signed by `anchor_key` against `sink`, with its journal
/// entry under `journal_key`, the signer journal key; the entry enters safe
/// mode when the store is not in it.
///
/// # Errors
///
/// Returns [`RestoreError::NotSigner`] for another journal key,
/// [`RestoreError::Sink`] when the sink cannot be read, and another
/// [`RestoreError`] when the store, a key or the sink refuses; a refused
/// commit stores nothing, and a failed publish leaves the epoch for the
/// next publisher run.
pub async fn restore_anchor(
    pool: &PgPool,
    sink: &Sink,
    anchor_key: &dyn RecordSigner,
    journal_key: &dyn JournalSigner,
    policy: SegmentPolicy,
) -> Result<Restored, RestoreError> {
    if journal_key.role() != SigningRole::Signer {
        return Err(RestoreError::NotSigner);
    }
    // NOTE: no specification governs this: our own design; a head the store signed before the restore publishes first, so the epoch chains to it.
    anchor::publish_heads(pool, sink).await?;
    let records = sink.records().await.map_err(RestoreError::Sink)?;
    let published: Vec<HeadRecord> = records.heads().cloned().collect();
    let sink_highest = highest(&records);
    let (mut tx, head) = begin(pool).await?;
    let heads = sink_heads(&mut tx, &published).await?;
    let leaves = anchor::heads(&mut tx).await?;
    let restored_root = hex::encode(leaves_root(&leaves)?);
    let signed_at = anchor::now(&mut tx).await?;
    let restore_point = restore_point(&mut tx, signed_at).await?;
    let previous_head = match heads.newest {
        Some(root) => root.to_vec(),
        None => anchor::newest_root(&mut tx)
            .await?
            .unwrap_or_else(|| merkle::root::<&[u8]>(&[]).to_vec()),
    };
    let frame = RestoreFrame::RestoreEpoch(EpochFields {
        signed_at,
        restore_point,
        restored_at: signed_at,
        restored_root: restored_root.clone(),
        behind_root: heads.behind.map(|(_, root)| hex::encode(root)),
        superseded_roots: heads.superseded.iter().map(hex::encode).collect(),
        previous_head: hex::encode(&previous_head),
        hash_algorithm: HASH_ALGORITHM.to_owned(),
    });
    let signature = anchor_key
        .sign(&frame.bytes().map_err(AnchorError::Frame)?)
        .map_err(AnchorError::Sign)?;
    let mode = journal::safe_mode::safe_mode(&mut tx).await?;
    let window = mode.is_none().then(|| Window::of(&head, sink_highest));
    let entry = serde_json::value::to_raw_value(&EpochEntry {
        kind: EntryType::RestoreEpoch.name(),
        restored_root: &restored_root,
        restore_point,
        restored_at: signed_at,
        superseded: heads.superseded.len(),
        window_store_seq: window.map(|window| window.store_seq),
        window_sink_seq: window.map(|window| window.sink_seq),
    })
    .map_err(JournalError::Frame)?;
    let appended = if mode.is_some() {
        let view = SinkView {
            highest: sink_highest,
            writable: true,
        };
        journal::append(&mut tx, journal_key, &entry, view).await?
    } else {
        journal::safe_mode::enter(
            &mut tx,
            journal_key,
            &head,
            sink_highest,
            &entry,
            EnteredBy::RestoreEpoch,
        )
        .await?
    };
    let epoch_id = insert_epoch(
        &mut tx,
        &NewEpoch {
            restore_point,
            signed_at,
            leaves: &leaves,
            heads: &heads,
            restored_root: root_bytes(&restored_root)?,
            previous_head: &previous_head,
            journal_entry: appended.entry_hash,
            fingerprint: anchor_key.fingerprint(),
            signature: &signature,
        },
    )
    .await?;
    tx.commit().await?;
    for root in &heads.superseded {
        tracing::warn!(
            root = hex::encode(root).as_str(),
            epoch = epoch_id,
            "published head superseded by a restore epoch"
        );
    }
    let published = publish(pool, sink, policy).await?;
    let published_heads = anchor::publish_heads(pool, sink).await?;
    Ok(Restored {
        epoch_id,
        journal_seq: appended.seq,
        entered_safe_mode: mode.is_none(),
        restore_point: restore_point.timestamp(),
        window_end: signed_at.timestamp(),
        behind_checkpoint: heads.behind.map(|(id, _)| id),
        superseded: heads.superseded.len(),
        published,
        heads: published_heads,
    })
}

/// What `restore-anchor --lost-instances` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostRecord {
    /// The record's id.
    pub epoch_id: i64,
    /// Its journal entry's sequence.
    pub journal_seq: i64,
    /// The instances it lists, sorted.
    pub lost_instances: Vec<Uuid>,
    /// The journal publisher run after the commit.
    pub published: Published,
    /// The heads published after the commit, the record among them.
    pub heads: Vec<HeadId>,
}

/// Writes and publishes the lost-instance record of the current safe
/// mode's restore epoch: every instance the recovery recorded as lost,
/// sorted, chained to the epoch.
///
/// # Errors
///
/// Returns [`RestoreError::NotSigner`] for another journal key,
/// [`RestoreError::NotInSafeMode`] outside safe mode,
/// [`RestoreError::NoEpoch`] before the safe mode's epoch,
/// [`RestoreError::LostInstancesSigned`] when the epoch has its record,
/// and another [`RestoreError`] as [`restore_anchor`] does.
pub async fn lost_instances(
    pool: &PgPool,
    sink: &Sink,
    anchor_key: &dyn RecordSigner,
    journal_key: &dyn JournalSigner,
    policy: SegmentPolicy,
) -> Result<LostRecord, RestoreError> {
    if journal_key.role() != SigningRole::Signer {
        return Err(RestoreError::NotSigner);
    }
    let records = sink.records().await.map_err(RestoreError::Sink)?;
    let sink_highest = highest(&records);
    let (mut tx, _head) = begin(pool).await?;
    let mode = journal::safe_mode::safe_mode(&mut tx)
        .await?
        .ok_or(RestoreError::NotInSafeMode)?;
    let epoch: Option<i64> = sqlx::query_scalar(
        "SELECT e.epoch_id FROM restore_epoch e JOIN journal_outbox o \
           ON o.entry_hash = e.journal_entry AND o.superseded_by IS NULL \
         WHERE e.record_kind = 'epoch' AND o.seq >= $1 ORDER BY e.epoch_id DESC LIMIT 1",
    )
    .bind(mode.journal_seq)
    .fetch_optional(&mut *tx)
    .await?;
    let epoch_id = epoch.ok_or(RestoreError::NoEpoch)?;
    let signed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM restore_epoch WHERE record_kind = 'lost_instances' \
         AND epoch_id > $1)",
    )
    .bind(epoch_id)
    .fetch_one(&mut *tx)
    .await?;
    if signed {
        return Err(RestoreError::LostInstancesSigned);
    }
    let lost: Vec<Uuid> = sqlx::query_scalar(
        "SELECT execution_id FROM lost_instance WHERE safe_mode_id = $1 ORDER BY execution_id",
    )
    .bind(mode.id)
    .fetch_all(&mut *tx)
    .await?;
    let root = hex::encode(instances_root(&lost));
    let previous_head = anchor::newest_root(&mut tx)
        .await?
        .ok_or(RestoreError::NoEpoch)?;
    let signed_at = anchor::now(&mut tx).await?;
    let frame = RestoreFrame::LostInstances(LostFields {
        signed_at,
        lost_instances: lost.iter().map(|id| id.hyphenated().to_string()).collect(),
        merkle_root: root.clone(),
        previous_head: hex::encode(&previous_head),
        hash_algorithm: HASH_ALGORITHM.to_owned(),
    });
    let signature = anchor_key
        .sign(&frame.bytes().map_err(AnchorError::Frame)?)
        .map_err(AnchorError::Sign)?;
    let entry = serde_json::value::to_raw_value(&LostEntry {
        kind: EntryType::LostInstances.name(),
        merkle_root: &root,
        lost: lost.len(),
    })
    .map_err(JournalError::Frame)?;
    let view = SinkView {
        highest: sink_highest,
        writable: true,
    };
    let appended = journal::append(&mut tx, journal_key, &entry, view).await?;
    let record_id: i64 = sqlx::query_scalar(
        "INSERT INTO restore_epoch (record_kind, lost_instances, merkle_root, previous_head, \
         journal_entry, key_id, signature, signed_at, signature_algorithm, hash_algorithm) \
         VALUES ('lost_instances', $1, $2, $3, $4, $5, $6, \
         'epoch'::timestamptz + ($7::bigint::text || ' microseconds')::interval, $8, $9) \
         RETURNING epoch_id",
    )
    .bind(&lost)
    .bind(root_bytes(&root)?.as_slice())
    .bind(previous_head)
    .bind(appended.entry_hash.as_slice())
    .bind(anchor_key.fingerprint().as_slice())
    .bind(signature)
    .bind(signed_at.as_microsecond())
    .bind(SIGNATURE_ALGORITHM)
    .bind(HASH_ALGORITHM)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    let published = publish(pool, sink, policy).await?;
    let heads = anchor::publish_heads(pool, sink).await?;
    Ok(LostRecord {
        epoch_id: record_id,
        journal_seq: appended.seq,
        lost_instances: lost,
        published,
        heads,
    })
}
