// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The control-plane journal's outbox write (`docs/architecture.md`
//! section 8.5).
//!
//! A control-plane change writes its row, one `journal_outbox` row and the
//! new `journal_head` in one transaction. The sequence comes from one
//! transaction-level advisory lock taken before `journal_head` is read, so
//! sequence numbers are gap-free and journal order is commit order. The
//! entry is framed with its sequence, the previous entry's hash, the
//! cluster identity and the signing role, signed with the acting role's
//! journal key, and hashed with SHA-256. A failed write fails the
//! transaction, which refuses the change. No specification governs this:
//! our own design.

use sha2::{Digest as _, Sha256};
use sqlx::{PgPool, Postgres, Transaction};

/// The advisory lock that allocates journal sequence numbers.
pub const SEQUENCE_LOCK: i64 = 0x4654_4a4f_5552_4e01;

/// The role whose journal key signs an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigningRole {
    /// The application role: `serve` and `migrate`.
    Application,
    /// The privacy role.
    Privacy,
    /// The signer role.
    Signer,
}

impl SigningRole {
    /// Returns the role as the outbox names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Application => "application",
            Self::Privacy => "privacy",
            Self::Signer => "signer",
        }
    }
}

/// A role's journal key: an RFC 9980 ML-DSA-65+Ed25519 key that signs each
/// entry its role writes.
pub trait JournalSigner: Send + Sync {
    /// Returns the role the key signs for.
    fn role(&self) -> SigningRole;

    /// Returns the key's 32-byte v6 fingerprint.
    fn fingerprint(&self) -> [u8; 32];

    /// Returns the binary `OpenPGP` v6 signature packet over `entry`.
    ///
    /// # Errors
    ///
    /// Returns the signing failure.
    fn sign(&self, entry: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>>;
}

/// The identity of the cluster a control-plane change committed on: the
/// `system_identifier` of `pg_control_system()` and the timeline of the
/// current WAL file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClusterIdentity {
    /// The system identifier.
    pub system_identifier: i64,
    /// The timeline.
    pub timeline: i64,
}

/// The sink's highest entry, as the replica last read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SinkHead {
    /// Its sequence.
    pub seq: i64,
    /// Its entry hash.
    pub entry_hash: [u8; 32],
}

/// An outbox write that failed, which fails its change.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum JournalError {
    /// The store refused a statement of the write.
    #[error("the journal outbox write failed")]
    Store(#[from] sqlx::Error),
    /// The journal key did not sign.
    #[error("the journal key did not sign the entry")]
    Sign(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The entry could not be framed.
    #[error("the journal entry could not be framed")]
    Frame(#[source] serde_json::Error),
    /// The journal head is at the largest sequence.
    #[error("the journal sequence is exhausted")]
    Exhausted,
    /// The store's cluster identity differs from the one `journal_head`
    /// recorded at the last control-plane commit: a restore, which enters
    /// safe mode (`docs/architecture.md` section 8.5, "The check").
    #[error("the store's cluster identity changed since the last control-plane commit")]
    ClusterChanged {
        /// The identity `journal_head` recorded.
        recorded: ClusterIdentity,
        /// The store's identity now.
        current: ClusterIdentity,
    },
    /// The store is in safe mode, which refuses every control-plane change.
    #[error("the store is in safe mode")]
    SafeMode,
}

/// The entry an outbox row carries, as it was signed.
#[derive(serde::Serialize)]
struct Frame<'a> {
    seq: i64,
    prev_hash: Option<String>,
    cluster_system_identifier: i64,
    cluster_timeline: i64,
    signing_role: &'static str,
    entry: &'a serde_json::value::RawValue,
}

/// The journal head as one transaction reads it under the sequence lock.
struct Head {
    seq: i64,
    entry_hash: Option<Vec<u8>>,
    recorded: Option<ClusterIdentity>,
    current: ClusterIdentity,
}

/// Takes the sequence lock and reads the head, the identity it recorded
/// and the store's identity now.
async fn head(tx: &mut Transaction<'_, Postgres>) -> Result<Head, JournalError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SEQUENCE_LOCK)
        .execute(&mut **tx)
        .await?;
    let (seq, entry_hash, system, timeline): (i64, Option<Vec<u8>>, Option<i64>, Option<i64>) =
        sqlx::query_as(
            "SELECT seq, entry_hash, cluster_system_identifier, cluster_timeline FROM journal_head",
        )
        .fetch_one(&mut **tx)
        .await?;
    let (system_identifier, timeline_now): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT system_identifier FROM pg_control_system()), \
         (SELECT timeline_id::bigint FROM pg_split_walfile_name(pg_walfile_name(pg_current_wal_lsn())))",
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(Head {
        seq,
        entry_hash,
        recorded: system
            .zip(timeline)
            .map(|(system_identifier, timeline)| ClusterIdentity {
                system_identifier,
                timeline,
            }),
        current: ClusterIdentity {
            system_identifier,
            timeline: timeline_now,
        },
    })
}

/// Returns whether the latest `safe_mode` row of the store is an entry.
async fn in_safe_mode(tx: &mut Transaction<'_, Postgres>) -> Result<bool, JournalError> {
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM safe_mode ORDER BY safe_mode_id DESC LIMIT 1")
            .fetch_optional(&mut **tx)
            .await?;
    Ok(state.as_deref() == Some("entered"))
}

/// Frames, signs, hashes and inserts the outbox row at `seq`, and returns
/// its entry hash.
async fn write(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    seq: i64,
    prev: Option<&[u8]>,
    identity: ClusterIdentity,
    entry: &serde_json::value::RawValue,
) -> Result<[u8; 32], JournalError> {
    let frame = serde_json::to_vec(&Frame {
        seq,
        prev_hash: prev.map(hex),
        cluster_system_identifier: identity.system_identifier,
        cluster_timeline: identity.timeline,
        signing_role: signer.role().name(),
        entry,
    })
    .map_err(JournalError::Frame)?;
    let signature = signer.sign(&frame).map_err(JournalError::Sign)?;
    let entry_hash: [u8; 32] = Sha256::digest(&frame).into();
    sqlx::query(
        "INSERT INTO journal_outbox (seq, prev_hash, cluster_system_identifier, cluster_timeline, \
         signing_role, entry, signature, entry_hash, key_id, signature_algorithm, hash_algorithm) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'openpgp-v6-id30', 'sha-256')",
    )
    .bind(seq)
    .bind(prev)
    .bind(identity.system_identifier)
    .bind(identity.timeline)
    .bind(signer.role().name())
    .bind(&frame)
    .bind(signature)
    .bind(entry_hash.as_slice())
    .bind(signer.fingerprint().as_slice())
    .execute(&mut **tx)
    .await?;
    Ok(entry_hash)
}

/// Moves `journal_head` to the entry `seq` with `entry_hash`, committed on
/// the cluster `identity`.
async fn advance(
    tx: &mut Transaction<'_, Postgres>,
    seq: i64,
    entry_hash: &[u8; 32],
    identity: ClusterIdentity,
) -> Result<(), JournalError> {
    sqlx::query(
        "UPDATE journal_head SET seq = $1, entry_hash = $2, hash_algorithm = 'sha-256', \
         cluster_system_identifier = $3, cluster_timeline = $4",
    )
    .bind(seq)
    .bind(entry_hash.as_slice())
    .bind(identity.system_identifier)
    .bind(identity.timeline)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Appends `entry`, a JSON object, to the journal inside `tx`, and returns
/// its sequence number.
///
/// Under the sequence lock it runs the check of section 8.5: the store must
/// not be in safe mode, and its cluster identity must be the one
/// `journal_head` recorded at the last control-plane commit.
///
/// # Errors
///
/// Returns [`JournalError::SafeMode`] in safe mode,
/// [`JournalError::ClusterChanged`] when the identity changed, which the
/// caller answers with [`enter_safe_mode`], and another [`JournalError`]
/// when a statement fails, the key does not sign or the sequence is
/// exhausted; the caller's transaction then fails.
pub async fn append(
    tx: &mut Transaction<'_, Postgres>,
    signer: &dyn JournalSigner,
    entry: &serde_json::value::RawValue,
) -> Result<i64, JournalError> {
    let head = head(tx).await?;
    if in_safe_mode(tx).await? {
        return Err(JournalError::SafeMode);
    }
    if let Some(recorded) = head.recorded
        && recorded != head.current
    {
        return Err(JournalError::ClusterChanged {
            recorded,
            current: head.current,
        });
    }
    let seq = head.seq.checked_add(1).ok_or(JournalError::Exhausted)?;
    let entry_hash = write(
        tx,
        signer,
        seq,
        head.entry_hash.as_deref(),
        head.current,
        entry,
    )
    .await?;
    advance(tx, seq, &entry_hash, head.current).await?;
    Ok(seq)
}

/// The "safe mode entered" journal entry.
#[derive(serde::Serialize)]
struct SafeModeEntry {
    #[serde(rename = "type")]
    kind: &'static str,
    window_store_seq: i64,
    window_sink_seq: i64,
}

/// Enters safe mode in a transaction of its own: writes the "safe mode
/// entered" entry and its `safe_mode` row, and returns the entry's
/// sequence, or `None` when the store is in safe mode already.
///
/// The entry is allocated after the higher of `journal_head` and `sink`,
/// the sink's highest entry as the replica last read it, and the row
/// records both as the replay window (`docs/architecture.md` sections 8.5
/// and 25.1). `journal_head` moves to the entry only when the store holds
/// every entry below it.
///
/// # Errors
///
/// Returns [`JournalError`] when a statement fails, the key does not sign
/// or the sequence is exhausted; nothing is stored, and the next acting
/// request finds the difference again.
pub async fn enter_safe_mode(
    pool: &PgPool,
    signer: &dyn JournalSigner,
    sink: Option<SinkHead>,
) -> Result<Option<i64>, JournalError> {
    let mut tx = pool.begin().await?;
    let head = head(&mut tx).await?;
    if in_safe_mode(&mut tx).await? {
        return Ok(None);
    }
    let sink_seq = sink.map_or(0, |sink| sink.seq);
    let (below, prev) = match sink {
        Some(sink) if sink.seq > head.seq => (sink.seq, Some(sink.entry_hash.to_vec())),
        Some(_) | None => (head.seq, head.entry_hash.clone()),
    };
    let seq = below.checked_add(1).ok_or(JournalError::Exhausted)?;
    let entry = serde_json::value::to_raw_value(&SafeModeEntry {
        kind: "safe_mode_entered",
        window_store_seq: head.seq,
        window_sink_seq: sink_seq,
    })
    .map_err(JournalError::Frame)?;
    let entry_hash = write(&mut tx, signer, seq, prev.as_deref(), head.current, &entry).await?;
    if below == head.seq {
        advance(&mut tx, seq, &entry_hash, head.current).await?;
    }
    sqlx::query(
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq) \
         VALUES ('entered', $1, $2, $3, $4)",
    )
    .bind(seq)
    .bind(entry_hash.as_slice())
    .bind(head.seq)
    .bind(sink_seq)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(seq))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            // NOTE: writing to a String never fails (std::fmt::Write for String).
            let _written: std::fmt::Result = write!(out, "{byte:02x}");
            out
        })
}
