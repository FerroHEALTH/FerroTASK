// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The signer role's records: the segment anchors that let the retention
//! role delete history, and the signed aggregate heads it publishes to the
//! sink (`docs/architecture.md` sections 8.4 and 8.5).
//!
//! An anchor covers, for one instance, the run of its oldest rows that are
//! all past their retention, and signs the instance, the range, the chain
//! hash of the range's last row and the time. A head checkpoint lists every
//! active chain's head, sorted by instance id, and signs the RFC 6962
//! Merkle root over them with the time, the leaf count and the previous
//! head's root, a checkpoint's or a [`restore`] epoch's.
//! Every signature is an `OpenPGP` v6 signature by the
//! deployment's ML-DSA-65+Ed25519 anchor key (RFC 9980 algorithm ID 30). A
//! head is committed first and then published under the sink lock, which
//! sets its published mark; the heads publish in the order they were
//! signed. A run on a store behind the published heads refuses until the
//! restore epoch is written. No specification governs this: our own
//! design.

use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, PgConnection, PgPool, Postgres, Transaction};

use crate::clock::NOW_MICROS;
use crate::journal::check::{Restore, published_heads};
use crate::merkle;
use crate::restore::{self, StoredEpoch};
use crate::signed_time::SignedTime;
use crate::sink::record::{HeadKind, HeadRecord, Record};
use crate::sink::{SINK_LOCK, Sink, SinkError};

/// The transaction-level advisory lock that holds one signer run at a time.
pub const SIGNER_LOCK: i64 = 0x4654_5349_474e_5201;

/// The signature algorithm id every record of this module carries.
pub const SIGNATURE_ALGORITHM: &str = "openpgp-v6-id30";

/// The hash algorithm id of every chain hash and Merkle root.
pub const HASH_ALGORITHM: &str = "sha-256";

/// The key that signs the signer role's records: an RFC 9980
/// ML-DSA-65+Ed25519 `OpenPGP` key.
pub trait RecordSigner: Send + Sync {
    /// Returns the key's 32-byte v6 fingerprint.
    fn fingerprint(&self) -> [u8; 32];

    /// Returns the binary `OpenPGP` v6 signature packet over `frame`.
    ///
    /// # Errors
    ///
    /// Returns the signing failure.
    fn sign(&self, frame: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>>;
}

/// A signer run that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AnchorError {
    /// The store refused a statement.
    #[error("the store refused a statement of the signer")]
    Store(#[from] sqlx::Error),
    /// The anchor key did not sign.
    #[error("the anchor key did not sign")]
    Sign(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A frame could not be written.
    #[error("a signed frame could not be written")]
    Frame(#[source] serde_json::Error),
    /// A stored value is out of its range.
    #[error("the stored {what} is out of range")]
    Range {
        /// What.
        what: &'static str,
    },
    /// The sink did not take a head; the store holds it unpublished, and
    /// the next run publishes it.
    #[error("{head:?} could not be published")]
    Publish {
        /// The head.
        head: HeadId,
        /// Why.
        #[source]
        source: SinkError,
    },
    /// The store is behind the newest published head: a restore, which the
    /// signer answers with `ferrotask restore-anchor` before anything else
    /// (`docs/architecture.md` section 8.5).
    #[error("the store is behind the newest published head; run restore-anchor first")]
    Restore(Restore),
    /// The sink could not be read.
    #[error("the sink could not be read")]
    Sink(#[source] SinkError),
    /// The newest published head could not be compared with the store.
    #[error("the store could not be compared with the published heads")]
    Check(#[source] crate::journal::JournalError),
}

/// A stored head: a head checkpoint or a restore epoch record, by its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadId {
    /// A head checkpoint.
    Checkpoint(i64),
    /// A restore epoch or its lost-instance record.
    Epoch(i64),
}

/// The fields of an anchor as they are signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnchorFrame {
    /// Always `history_anchor`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The instance, as a UUID in its text form.
    pub instance_id: String,
    /// The first sequence number of the segment.
    pub first_seq: i64,
    /// The last sequence number of the segment.
    pub last_seq: i64,
    /// The chain hash of the last row, lower-case hexadecimal.
    pub head_hash: String,
    /// When the anchor was made.
    pub anchored_at: SignedTime,
    /// The algorithm of `head_hash`.
    pub hash_algorithm: String,
}

/// The fields of a head checkpoint as they are signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointFrame {
    /// Always `head_checkpoint`.
    #[serde(rename = "type")]
    pub kind: String,
    /// When the checkpoint was signed.
    pub signed_at: SignedTime,
    /// The number of leaves.
    pub leaf_count: i64,
    /// The Merkle root over the leaves, lower-case hexadecimal.
    pub merkle_root: String,
    /// The previous checkpoint's root, none for the first.
    pub previous_root: Option<String>,
    /// The algorithm of the roots.
    pub hash_algorithm: String,
}

impl AnchorFrame {
    /// Returns the bytes the signature covers.
    ///
    /// # Errors
    ///
    /// Returns the serialisation failure, which these fields never meet.
    pub fn bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }
}

impl CheckpointFrame {
    /// Returns the bytes the signature covers.
    ///
    /// # Errors
    ///
    /// Returns the serialisation failure, which these fields never meet.
    pub fn bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }
}

/// One active chain's head: a leaf of a head checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Leaf {
    /// The instance, as a UUID in its text form.
    pub instance_id: String,
    /// The head's sequence number.
    pub seq: i64,
    /// The head's chain hash, lower-case hexadecimal.
    pub chain_hash: String,
}

impl Leaf {
    /// Returns the leaf's bytes in the Merkle tree: the 16 bytes of the
    /// instance id, the sequence number as eight big-endian bytes and the
    /// 32 bytes of the chain hash.
    ///
    /// # Errors
    ///
    /// Returns [`AnchorError::Range`] for an instance id or a chain hash
    /// that does not read.
    pub fn bytes(&self) -> Result<Vec<u8>, AnchorError> {
        let mut bytes = Vec::with_capacity(56);
        bytes.extend(uuid_bytes(&self.instance_id)?);
        bytes.extend(self.seq.to_be_bytes());
        let mut hash = [0_u8; 32];
        hex::decode_to_slice(&self.chain_hash, &mut hash).map_err(|_not_hex| {
            AnchorError::Range {
                what: "leaf chain hash",
            }
        })?;
        bytes.extend(hash);
        Ok(bytes)
    }
}

/// Returns the Merkle root over `leaves`, in their order.
///
/// # Errors
///
/// As [`Leaf::bytes`].
pub fn leaves_root(leaves: &[Leaf]) -> Result<[u8; 32], AnchorError> {
    let bytes = leaves
        .iter()
        .map(Leaf::bytes)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(merkle::root(&bytes))
}

/// The 16 bytes of the UUID `text`, in its hyphenated form.
fn uuid_bytes(text: &str) -> Result<[u8; 16], AnchorError> {
    let digits: String = text.chars().filter(|c| *c != '-').collect();
    let mut bytes = [0_u8; 16];
    if text.len() != 36 {
        return Err(AnchorError::Range {
            what: "instance id",
        });
    }
    hex::decode_to_slice(digits, &mut bytes).map_err(|_not_hex| AnchorError::Range {
        what: "instance id",
    })?;
    Ok(bytes)
}

/// What one signer run did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignerRun {
    /// The anchors it wrote, by id.
    pub anchors: Vec<i64>,
    /// The checkpoint it wrote.
    pub checkpoint: Option<i64>,
    /// The checkpoints it published, by id, its own and any an earlier run
    /// left unpublished.
    pub published: Vec<i64>,
}

/// Runs the signer once: anchors every segment the retention role may
/// delete, writes a head checkpoint, then publishes every unpublished
/// head to `sink`.
///
/// # Errors
///
/// Returns [`AnchorError::Restore`] when the store lacks the newest head
/// the sink holds and no restore epoch supersedes it, before anything is
/// written, [`AnchorError::Publish`] when the sink does not take a head,
/// which stays unpublished for the next run, and another [`AnchorError`]
/// when a statement fails or the key does not sign; the step that failed
/// then commits nothing.
pub async fn run(
    pool: &PgPool,
    signer: &dyn RecordSigner,
    sink: &Sink,
) -> Result<SignerRun, AnchorError> {
    if let Some(newest) = sink.latest_head().await.map_err(AnchorError::Sink)? {
        let mut connection = pool.acquire().await?;
        if let Some(restore) = published_heads(&mut connection, &newest)
            .await
            .map_err(AnchorError::Check)?
            .restore()
        {
            return Err(AnchorError::Restore(restore));
        }
    }
    let anchors = anchors(pool, signer).await?;
    let checkpoint = checkpoint(pool, signer).await?;
    let published = publish(pool, sink).await?;
    Ok(SignerRun {
        anchors,
        checkpoint: Some(checkpoint),
        published,
    })
}

/// Opens a transaction under the signer lock.
async fn locked(pool: &PgPool) -> Result<Transaction<'static, Postgres>, AnchorError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SIGNER_LOCK)
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// Writes, in one transaction under the signer lock, one anchor per
/// instance whose oldest rows are past their retention, and returns their
/// ids.
///
/// # Errors
///
/// Returns [`AnchorError`] when a statement fails or the key does not
/// sign; nothing is then committed.
pub async fn anchors(pool: &PgPool, signer: &dyn RecordSigner) -> Result<Vec<i64>, AnchorError> {
    let mut tx = locked(pool).await?;
    let anchors = anchor_segments(&mut tx, signer).await?;
    tx.commit().await?;
    Ok(anchors)
}

/// Writes one head checkpoint over every active chain head, in one
/// transaction under the signer lock, and returns its id.
///
/// # Errors
///
/// Returns [`AnchorError`] when a statement fails or the key does not
/// sign; nothing is then committed.
pub async fn checkpoint(pool: &PgPool, signer: &dyn RecordSigner) -> Result<i64, AnchorError> {
    let mut tx = locked(pool).await?;
    let checkpoint = write_checkpoint(&mut tx, signer).await?;
    tx.commit().await?;
    Ok(checkpoint)
}

/// The instant of the database's clock, which every record of a run takes,
/// moved past the newest signed head so the heads' order is their signing
/// order.
pub(crate) async fn now(tx: &mut PgConnection) -> Result<SignedTime, AnchorError> {
    stored(sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT greatest({NOW_MICROS}, \
           (SELECT (extract(epoch FROM max(signed_at)) * 1000000)::bigint + 1 FROM ( \
              SELECT signed_at FROM head_checkpoint UNION ALL SELECT signed_at FROM restore_epoch) h))"
    )))
    .fetch_one(&mut *tx)
    .await?)
}

/// Reads `micros`, a stored time in microseconds since the Unix epoch, as
/// the time a signed record names.
///
/// # Errors
///
/// Returns [`AnchorError::Range`] for an instant a time cannot hold.
pub(crate) fn stored(micros: i64) -> Result<SignedTime, AnchorError> {
    SignedTime::from_microsecond(micros).ok_or(AnchorError::Range { what: "time" })
}

/// Returns the root of the newest signed head, a checkpoint's or a restore
/// epoch record's, which the next head names as its previous.
pub(crate) async fn newest_root(tx: &mut PgConnection) -> Result<Option<Vec<u8>>, AnchorError> {
    Ok(sqlx::query_scalar(
        "SELECT merkle_root FROM ( \
           SELECT merkle_root, signed_at, 0 AS kind, checkpoint_id AS id FROM head_checkpoint \
           UNION ALL SELECT merkle_root, signed_at, 1, epoch_id FROM restore_epoch) h \
         ORDER BY signed_at DESC, kind DESC, id DESC LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await?)
}

/// Writes one anchor per instance whose oldest rows are past their
/// retention, over the longest such run, unless an anchor already covers
/// it.
async fn anchor_segments(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn RecordSigner,
) -> Result<Vec<i64>, AnchorError> {
    // NOTE: no specification governs this: our own design; history_expired is the predicate the purge and anchor policies test.
    // NOTE: PROC 2.0.0 draft, "History model, Rules" rule 2: an execution's history goes as whole segments once it ended.
    let segments: Vec<(String, i64, i64, Vec<u8>)> = sqlx::query_as(
        "WITH rows AS ( \
           SELECT h.instance_id, h.seq, h.chain_hash, history_expired(h) AS expired, \
                  min(h.seq) OVER (PARTITION BY h.instance_id) AS oldest \
           FROM history h), \
         kept AS ( \
           SELECT instance_id, min(seq) FILTER (WHERE NOT expired) AS first_kept \
           FROM rows GROUP BY instance_id), \
         expired AS ( \
           SELECT r.instance_id, r.oldest AS first_seq, max(r.seq) AS last_seq \
           FROM rows r JOIN kept k USING (instance_id) \
           WHERE r.expired AND (k.first_kept IS NULL OR r.seq < k.first_kept) \
           GROUP BY r.instance_id, r.oldest), \
         segment AS ( \
           SELECT e.instance_id, e.first_seq, \
             CASE WHEN NOT EXISTS (SELECT FROM history_segment g WHERE g.instance_id = e.instance_id) \
               THEN e.last_seq \
               ELSE (SELECT max(g.last_seq) FROM history_segment g \
                     WHERE g.instance_id = e.instance_id AND g.last_seq <= e.last_seq \
                       AND EXISTS (SELECT FROM history_segment d \
                                   WHERE d.instance_id = e.instance_id AND d.ends_execution)) \
             END AS last_seq \
           FROM expired e) \
         SELECT s.instance_id::text, s.first_seq, s.last_seq, cut.chain_hash \
         FROM segment s \
         JOIN history cut ON cut.instance_id = s.instance_id AND cut.seq = s.last_seq \
         WHERE s.last_seq IS NOT NULL AND NOT EXISTS ( \
           SELECT FROM history_anchor a \
           WHERE a.instance_id = s.instance_id AND a.first_seq = s.first_seq \
             AND a.last_seq >= s.last_seq) \
         ORDER BY s.instance_id",
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut anchors = Vec::with_capacity(segments.len());
    for (instance_id, first_seq, last_seq, head_hash) in segments {
        let anchored_at = now(&mut *tx).await?;
        let frame = AnchorFrame {
            kind: "history_anchor".to_owned(),
            instance_id: instance_id.clone(),
            first_seq,
            last_seq,
            head_hash: hex::encode(&head_hash),
            anchored_at,
            hash_algorithm: HASH_ALGORITHM.to_owned(),
        };
        let signature = signer
            .sign(&frame.bytes().map_err(AnchorError::Frame)?)
            .map_err(AnchorError::Sign)?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO history_anchor (instance_id, first_seq, last_seq, head_hash, anchored_at, \
             key_id, signature, signature_algorithm, hash_algorithm) \
             VALUES ($1::uuid, $2, $3, $4, \
             'epoch'::timestamptz + ($5::bigint::text || ' microseconds')::interval, $6, $7, $8, $9) \
             RETURNING anchor_id",
        )
        .bind(&instance_id)
        .bind(first_seq)
        .bind(last_seq)
        .bind(&head_hash)
        .bind(anchored_at.as_microsecond())
        .bind(signer.fingerprint().as_slice())
        .bind(signature)
        .bind(SIGNATURE_ALGORITHM)
        .bind(HASH_ALGORITHM)
        .fetch_one(&mut **tx)
        .await?;
        anchors.push(id);
    }
    Ok(anchors)
}

/// Reads every active chain's head, sorted by instance id.
pub(crate) async fn heads(tx: &mut PgConnection) -> Result<Vec<Leaf>, AnchorError> {
    let rows: Vec<(String, i64, Vec<u8>)> = sqlx::query_as(
        "SELECT DISTINCT ON (instance_id) instance_id::text, seq, chain_hash \
         FROM history ORDER BY instance_id, seq DESC",
    )
    .fetch_all(&mut *tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(instance_id, seq, chain_hash)| Leaf {
            instance_id,
            seq,
            chain_hash: hex::encode(chain_hash),
        })
        .collect())
}

/// Writes one head checkpoint over every active chain head.
async fn write_checkpoint(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn RecordSigner,
) -> Result<i64, AnchorError> {
    let leaves = heads(&mut *tx).await?;
    let root = leaves_root(&leaves)?;
    let previous = newest_root(&mut *tx).await?;
    let leaf_count = i64::try_from(leaves.len())
        .map_err(|_too_many| AnchorError::Range { what: "leaf count" })?;
    let frame = CheckpointFrame {
        kind: "head_checkpoint".to_owned(),
        signed_at: now(&mut *tx).await?,
        leaf_count,
        merkle_root: hex::encode(root),
        previous_root: previous.as_deref().map(hex::encode),
        hash_algorithm: HASH_ALGORITHM.to_owned(),
    };
    let signature = signer
        .sign(&frame.bytes().map_err(AnchorError::Frame)?)
        .map_err(AnchorError::Sign)?;
    let leaves = serde_json::to_string(&leaves).map_err(AnchorError::Frame)?;
    Ok(sqlx::query_scalar(
        "INSERT INTO head_checkpoint (signed_at, leaf_count, leaves, merkle_root, previous_root, \
         key_id, signature, signature_algorithm, hash_algorithm) \
         VALUES ('epoch'::timestamptz + ($1::bigint::text || ' microseconds')::interval, $2, $3::jsonb, $4, $5, $6, \
         $7, $8, $9) RETURNING checkpoint_id",
    )
    .bind(frame.signed_at.as_microsecond())
    .bind(i32::try_from(leaf_count).map_err(|_too_many| AnchorError::Range { what: "leaf count" })?)
    .bind(leaves)
    .bind(root.as_slice())
    .bind(previous)
    .bind(signer.fingerprint().as_slice())
    .bind(signature)
    .bind(SIGNATURE_ALGORITHM)
    .bind(HASH_ALGORITHM)
    .fetch_one(&mut **tx)
    .await?)
}

/// A head checkpoint as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCheckpoint {
    /// Its id.
    pub checkpoint_id: i64,
    /// The signed fields.
    pub frame: CheckpointFrame,
    /// The leaves.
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

impl StoredCheckpoint {
    /// Returns the head record the sink holds for it.
    ///
    /// # Errors
    ///
    /// Returns [`AnchorError::Frame`] when the frame does not serialise and
    /// [`AnchorError::Range`] for a stored root or key id of the wrong
    /// length.
    pub fn record(&self) -> Result<HeadRecord, AnchorError> {
        let mut merkle_root = [0_u8; 32];
        hex::decode_to_slice(&self.frame.merkle_root, &mut merkle_root).map_err(|_not_hex| {
            AnchorError::Range {
                what: "merkle root",
            }
        })?;
        Ok(HeadRecord {
            head_kind: HeadKind::Checkpoint,
            frame: self.frame.bytes().map_err(AnchorError::Frame)?,
            signature: self.signature.clone(),
            key_id: self
                .key_id
                .as_slice()
                .try_into()
                .map_err(|_not_32| AnchorError::Range { what: "key id" })?,
            signature_algorithm: self.signature_algorithm.clone(),
            hash_algorithm: self.frame.hash_algorithm.clone(),
            merkle_root,
        })
    }
}

/// The columns of a stored checkpoint.
type CheckpointRow = (
    i64,
    i64,
    i32,
    sqlx::types::Json<Vec<Leaf>>,
    Vec<u8>,
    Option<Vec<u8>>,
    String,
    Vec<u8>,
    Vec<u8>,
    String,
    bool,
);

/// Reads every head checkpoint the store holds, oldest first.
///
/// # Errors
///
/// Returns [`AnchorError::Store`] when the read fails and
/// [`AnchorError::Range`] for a stored count out of range.
pub async fn checkpoints<'c, E>(executor: E) -> Result<Vec<StoredCheckpoint>, AnchorError>
where
    E: sqlx::Executor<'c, Database = Postgres>,
{
    let rows: Vec<CheckpointRow> = sqlx::query_as(
        "SELECT checkpoint_id, \
         (extract(epoch FROM signed_at) * 1000000)::bigint, leaf_count, leaves, merkle_root, \
         previous_root, hash_algorithm, key_id, signature, signature_algorithm, \
         published_at IS NOT NULL \
         FROM head_checkpoint ORDER BY checkpoint_id",
    )
    .fetch_all(executor)
    .await?;
    rows.into_iter()
        .map(
            |(
                checkpoint_id,
                signed_at,
                leaf_count,
                leaves,
                merkle_root,
                previous_root,
                hash_algorithm,
                key_id,
                signature,
                signature_algorithm,
                published,
            )| {
                Ok(StoredCheckpoint {
                    checkpoint_id,
                    frame: CheckpointFrame {
                        kind: "head_checkpoint".to_owned(),
                        signed_at: stored(signed_at)?,
                        leaf_count: i64::from(leaf_count),
                        merkle_root: hex::encode(merkle_root),
                        previous_root: previous_root.as_deref().map(hex::encode),
                        hash_algorithm,
                    },
                    leaves: leaves.0,
                    key_id,
                    signature,
                    signature_algorithm,
                    published,
                })
            },
        )
        .collect()
}

/// A stored head of either kind, in the order the heads were signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredHead {
    /// A head checkpoint.
    Checkpoint(StoredCheckpoint),
    /// A restore epoch or its lost-instance record.
    Epoch(StoredEpoch),
}

impl StoredHead {
    /// Returns the head's id.
    #[must_use]
    pub const fn id(&self) -> HeadId {
        match self {
            Self::Checkpoint(checkpoint) => HeadId::Checkpoint(checkpoint.checkpoint_id),
            Self::Epoch(epoch) => HeadId::Epoch(epoch.epoch_id),
        }
    }

    /// Returns when the head was signed.
    #[must_use]
    pub const fn signed_at(&self) -> SignedTime {
        match self {
            Self::Checkpoint(checkpoint) => checkpoint.frame.signed_at,
            Self::Epoch(epoch) => epoch.frame.signed_at(),
        }
    }

    /// Returns whether the sink holds it, as its mark records.
    #[must_use]
    pub const fn published(&self) -> bool {
        match self {
            Self::Checkpoint(checkpoint) => checkpoint.published,
            Self::Epoch(epoch) => epoch.published,
        }
    }

    /// Returns the head record the sink holds for it.
    ///
    /// # Errors
    ///
    /// As [`StoredCheckpoint::record`].
    pub fn record(&self) -> Result<HeadRecord, AnchorError> {
        match self {
            Self::Checkpoint(checkpoint) => checkpoint.record(),
            Self::Epoch(epoch) => epoch.record(),
        }
    }
}

/// Reads every stored head of both kinds, in the order they were signed.
///
/// # Errors
///
/// Returns [`AnchorError::Store`] when a read fails and
/// [`AnchorError::Range`] for a stored value out of range.
pub async fn stored_heads(connection: &mut PgConnection) -> Result<Vec<StoredHead>, AnchorError> {
    let mut heads: Vec<StoredHead> = checkpoints(&mut *connection)
        .await?
        .into_iter()
        .map(StoredHead::Checkpoint)
        .chain(
            restore::epochs(&mut *connection)
                .await?
                .into_iter()
                .map(StoredHead::Epoch),
        )
        .collect();
    heads.sort_by_key(|head| (head.signed_at(), matches!(head, StoredHead::Epoch(_))));
    Ok(heads)
}

/// Publishes every unpublished head to `sink` as [`publish_heads`] does.
///
/// Restore epoch records publish too, in the order they were signed; it
/// returns the ids of the checkpoints among them.
///
/// # Errors
///
/// As [`publish_heads`].
pub async fn publish(pool: &PgPool, sink: &Sink) -> Result<Vec<i64>, AnchorError> {
    Ok(publish_heads(pool, sink)
        .await?
        .into_iter()
        .filter_map(|head| match head {
            HeadId::Checkpoint(id) => Some(id),
            HeadId::Epoch(_) => None,
        })
        .collect())
}

/// Publishes every unpublished head to `sink`, in the order they were
/// signed, under the sink lock, marking each once the sink holds it, and
/// returns their ids.
///
/// # Errors
///
/// Returns [`AnchorError::Publish`] naming the first head the sink did not
/// take; the ones before it stay published.
pub async fn publish_heads(pool: &PgPool, sink: &Sink) -> Result<Vec<HeadId>, AnchorError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SINK_LOCK)
        .execute(&mut *tx)
        .await?;
    let pending: Vec<StoredHead> = stored_heads(&mut tx)
        .await?
        .into_iter()
        .filter(|head| !head.published())
        .collect();
    let Some(first) = pending.first() else {
        tx.commit().await?;
        return Ok(Vec::new());
    };
    let held = sink
        .records()
        .await
        .map_err(|source| AnchorError::Publish {
            head: first.id(),
            source,
        })?;
    let mut published = Vec::with_capacity(pending.len());
    for head in pending {
        let record = head.record()?;
        // NOTE: no specification governs this: our own design; a run that ended before its mark finds its head already in the sink.
        if !held.heads().any(|held| *held == record)
            && let Err(source) = sink.append(&Record::Head(record)).await
        {
            tx.commit().await?;
            return Err(AnchorError::Publish {
                head: head.id(),
                source,
            });
        }
        match head.id() {
            HeadId::Checkpoint(id) => sqlx::query(
                "UPDATE head_checkpoint SET published_at = clock_timestamp() WHERE checkpoint_id = $1",
            )
            .bind(id),
            HeadId::Epoch(id) => sqlx::query(
                "UPDATE restore_epoch SET published_at = clock_timestamp() WHERE epoch_id = $1",
            )
            .bind(id),
        }
        .execute(&mut *tx)
        .await?;
        published.push(head.id());
    }
    tx.commit().await?;
    Ok(published)
}
