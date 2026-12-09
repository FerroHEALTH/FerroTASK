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
use sqlx::PgConnection;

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
    /// The journal head is at the largest sequence.
    #[error("the journal sequence is exhausted")]
    Exhausted,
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

/// Appends `entry`, a JSON object, to the journal inside the transaction
/// `tx` holds, and returns its sequence number.
///
/// # Errors
///
/// Returns [`JournalError`] when a statement fails, the key does not sign
/// or the sequence is exhausted; the caller's transaction then fails.
pub async fn append(
    tx: &mut PgConnection,
    signer: &dyn JournalSigner,
    entry: &serde_json::value::RawValue,
) -> Result<i64, JournalError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SEQUENCE_LOCK)
        .execute(&mut *tx)
        .await?;
    let (seq, prev): (i64, Option<Vec<u8>>) =
        sqlx::query_as("SELECT seq, entry_hash FROM journal_head")
            .fetch_one(&mut *tx)
            .await?;
    let seq = seq.checked_add(1).ok_or(JournalError::Exhausted)?;
    let (system, timeline): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT system_identifier FROM pg_control_system()), \
         (SELECT timeline_id::bigint FROM pg_split_walfile_name(pg_walfile_name(pg_current_wal_lsn())))",
    )
    .fetch_one(&mut *tx)
    .await?;
    let frame = serde_json::to_vec(&Frame {
        seq,
        prev_hash: prev.as_deref().map(hex),
        cluster_system_identifier: system,
        cluster_timeline: timeline,
        signing_role: signer.role().name(),
        entry,
    })
    .map_err(|error| JournalError::Sign(Box::new(error)))?;
    let signature = signer.sign(&frame).map_err(JournalError::Sign)?;
    let entry_hash: [u8; 32] = Sha256::digest(&frame).into();
    sqlx::query(
        "INSERT INTO journal_outbox (seq, prev_hash, cluster_system_identifier, cluster_timeline, \
         signing_role, entry, signature, entry_hash, key_id, signature_algorithm, hash_algorithm) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'openpgp-v6-id30', 'sha-256')",
    )
    .bind(seq)
    .bind(prev)
    .bind(system)
    .bind(timeline)
    .bind(signer.role().name())
    .bind(&frame)
    .bind(signature)
    .bind(entry_hash.as_slice())
    .bind(signer.fingerprint().as_slice())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE journal_head SET seq = $1, entry_hash = $2, hash_algorithm = 'sha-256', \
         cluster_system_identifier = $3, cluster_timeline = $4",
    )
    .bind(seq)
    .bind(entry_hash.as_slice())
    .bind(system)
    .bind(timeline)
    .execute(&mut *tx)
    .await?;
    Ok(seq)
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
