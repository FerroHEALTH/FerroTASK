// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The application role's `subject_key` rows: one pseudonymisation key per
//! EHR, made on first use, and the lookup-key rotation
//! (`docs/architecture.md` sections 8.5 and 25.9).
//!
//! The first key of an EHR is made in a short transaction of its own,
//! before the evaluation's CDR calls: it takes the subject-key lock in
//! shared mode, reads the current lookup key from the `lookup_key` row,
//! takes a per-subject lock keyed by the first 64 bits of the EHR id's HMAC
//! under that key, and searches under every retained lookup key before it
//! inserts, so one EHR never gets two rows across key versions and two
//! evaluations on two replicas make one row. `keys rotate-lookup` takes the
//! subject-key lock in exclusive mode, so the current key never changes
//! under an insert. No specification governs this: our own design.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::seal::{INDEX_ALGORITHM, Kek, LookupKeys, SEAL_ALGORITHM, SealError, SubjectKey};

/// The advisory lock every `subject_key` insert takes in shared mode and a
/// lookup-key rotation in exclusive mode.
pub const SUBJECT_KEY_LOCK: i64 = 0x4654_5355_424b_4501;

/// The column the EHR id is sealed in on its own key row.
pub const EHR_ID_COLUMN: &str = "subject_key.ehr_id_sealed";

/// A `subject_key` operation that failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SubjectError {
    /// A statement failed.
    #[error("a subject key statement failed")]
    Store(#[from] sqlx::Error),
    /// A key, a sealed value or a wrapped key is refused.
    #[error(transparent)]
    Seal(#[from] SealError),
    /// The `lookup_key` row names a key this replica does not hold.
    #[error("the current lookup key {id} is not configured on this replica")]
    LookupKeyMissing {
        /// The key the row names.
        id: String,
    },
    /// The `lookup_key` row names no key, and this replica holds more than
    /// one, so it cannot tell which is current.
    #[error("the store names no current lookup key and several are configured")]
    NoCurrentLookupKey,
    /// A row's key is wrapped under a key-encryption key this replica does
    /// not hold.
    #[error(
        "subject key {key_id} is wrapped under key-encryption key {kek_id}, which is not configured"
    )]
    KekMissing {
        /// The row's key id.
        key_id: Uuid,
        /// The key-encryption key it names.
        kek_id: String,
    },
    /// A stored index has the wrong length.
    #[error("a stored EHR index has the wrong length")]
    Malformed,
}

/// The id of the current lookup key, recording the one configured key when
/// the store names none yet.
async fn current_lookup(
    connection: &mut PgConnection,
    lookup: &LookupKeys,
) -> Result<String, SubjectError> {
    let named: Option<String> = sqlx::query_scalar("SELECT lookup_key_id FROM lookup_key")
        .fetch_one(&mut *connection)
        .await?;
    let id = if let Some(id) = named {
        id
    } else {
        let only = lookup.only().ok_or(SubjectError::NoCurrentLookupKey)?;
        sqlx::query("UPDATE lookup_key SET lookup_key_id = $1 WHERE lookup_key_id IS NULL")
            .bind(only)
            .execute(&mut *connection)
            .await?;
        sqlx::query_scalar("SELECT lookup_key_id FROM lookup_key")
            .fetch_one(&mut *connection)
            .await?
    };
    lookup
        .get(&id)
        .map_err(|_unknown| SubjectError::LookupKeyMissing { id: id.clone() })?;
    Ok(id)
}

/// The first 64 bits of `index`, as the per-subject lock's key.
fn lock_key(index: &[u8; 32]) -> i64 {
    let (first, _rest) = index.split_at(8);
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(first);
    i64::from_be_bytes(bytes)
}

/// Returns the key of `ehr_id`, making and storing it on first use.
///
/// # Errors
///
/// Returns [`SubjectError::LookupKeyMissing`] when the store's current
/// lookup key is not configured here, [`SubjectError::KekMissing`] for a
/// row wrapped under another key-encryption key, and another
/// [`SubjectError`] when a statement fails or a key does not open.
pub async fn key_for(
    pool: &PgPool,
    ehr_id: &str,
    lookup: &LookupKeys,
    kek: &Kek,
) -> Result<SubjectKey, SubjectError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock_shared($1)")
        .bind(SUBJECT_KEY_LOCK)
        .execute(&mut *tx)
        .await?;
    let current_id = current_lookup(&mut tx, lookup).await?;
    let current = lookup.get(&current_id)?;
    let index = current.index(ehr_id);
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(lock_key(&index))
        .execute(&mut *tx)
        .await?;
    let found: Option<(Uuid, Vec<u8>, String, String)> = sqlx::query_as(
        "SELECT key_id, wrapped_key, wrap_algorithm, kek_id FROM subject_key \
         WHERE ehr_index = ANY($1)",
    )
    .bind(lookup.indexes(ehr_id))
    .fetch_optional(&mut *tx)
    .await?;
    let key = if let Some((key_id, wrapped, algorithm, kek_id)) = found {
        if kek_id != kek.id() {
            return Err(SubjectError::KekMissing { key_id, kek_id });
        }
        kek.unwrap_key(key_id, &algorithm, &wrapped)?
    } else {
        let key = SubjectKey::generate()?;
        sqlx::query(
            "INSERT INTO subject_key (key_id, ehr_index, ehr_index_algorithm, lookup_key_id, \
             ehr_id_sealed, seal_algorithm, wrapped_key, wrap_algorithm, kek_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $6, $8)",
        )
        .bind(key.key_id())
        .bind(index.as_slice())
        .bind(INDEX_ALGORITHM)
        .bind(&current_id)
        .bind(key.seal(EHR_ID_COLUMN, ehr_id.as_bytes())?)
        .bind(SEAL_ALGORITHM)
        .bind(kek.wrap(&key)?)
        .bind(kek.id())
        .execute(&mut *tx)
        .await?;
        key
    };
    tx.commit().await?;
    Ok(key)
}

/// Returns the key of `ehr_id` when one is stored, never making one.
///
/// # Errors
///
/// Returns [`SubjectError::KekMissing`] for a row wrapped under another
/// key-encryption key, and another [`SubjectError`] when the statement
/// fails or the key does not open.
pub async fn existing(
    pool: &PgPool,
    ehr_id: &str,
    lookup: &LookupKeys,
    kek: &Kek,
) -> Result<Option<SubjectKey>, SubjectError> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT key_id FROM subject_key WHERE ehr_index = ANY($1)")
            .bind(lookup.indexes(ehr_id))
            .fetch_optional(pool)
            .await?;
    match found {
        Some(key_id) => key_by_id(pool, key_id, kek).await,
        None => Ok(None),
    }
}

/// Returns the subject key `key_id`, `None` once an erasure deleted it.
///
/// # Errors
///
/// Returns [`SubjectError::KekMissing`] for a row wrapped under another
/// key-encryption key, and another [`SubjectError`] when the statement
/// fails or the key does not open.
pub async fn key_by_id<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    key_id: Uuid,
    kek: &Kek,
) -> Result<Option<SubjectKey>, SubjectError> {
    let found: Option<(Vec<u8>, String, String)> = sqlx::query_as(
        "SELECT wrapped_key, wrap_algorithm, kek_id FROM subject_key WHERE key_id = $1",
    )
    .bind(key_id)
    .fetch_optional(executor)
    .await?;
    let Some((wrapped, algorithm, wrapped_under)) = found else {
        return Ok(None);
    };
    if wrapped_under != kek.id() {
        return Err(SubjectError::KekMissing {
            key_id,
            kek_id: wrapped_under,
        });
    }
    Ok(Some(kek.unwrap_key(key_id, &algorithm, &wrapped)?))
}

/// How the subject key of one work plan execution reads.
#[derive(Debug)]
#[non_exhaustive]
pub enum ExecutionKey {
    /// The execution seals nothing.
    Unsealed,
    /// The execution's key, opened under the key-encryption key.
    Open(std::sync::Arc<SubjectKey>),
    /// The execution is sealed and no key-encryption key was given.
    Locked,
    /// The execution's key was erased.
    Erased,
}

/// The columns of an execution's key read: the execution, its key id, and
/// the key's wrapped bytes, algorithm and key-encryption key.
type ExecutionKeyRow = (
    Uuid,
    Option<Uuid>,
    Option<Vec<u8>>,
    Option<String>,
    Option<String>,
);

/// Opens, in one statement, the subject key of each execution of
/// `executions` under `kek`; an execution the store does not hold is left
/// out.
///
/// # Errors
///
/// Returns [`SubjectError::KekMissing`] for a key wrapped under another
/// key-encryption key, and another [`SubjectError`] when the statement fails
/// or a key does not open.
pub async fn keys_of_executions<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    executions: &[Uuid],
    kek: Option<&Kek>,
) -> Result<std::collections::BTreeMap<Uuid, ExecutionKey>, SubjectError> {
    let rows: Vec<ExecutionKeyRow> = sqlx::query_as(
        "SELECT p.execution_id, p.key_id, s.wrapped_key, s.wrap_algorithm, s.kek_id \
             FROM work_plan_execution p LEFT JOIN subject_key s ON s.key_id = p.key_id \
             WHERE p.execution_id = ANY($1)",
    )
    .bind(executions)
    .fetch_all(executor)
    .await?;
    let mut keys = std::collections::BTreeMap::new();
    for (execution, key_id, wrapped, algorithm, wrapped_under) in rows {
        let key = match (key_id, wrapped, algorithm, wrapped_under, kek) {
            (None, ..) => ExecutionKey::Unsealed,
            (Some(_), _, _, _, None) => ExecutionKey::Locked,
            (Some(key_id), Some(wrapped), Some(algorithm), Some(wrapped_under), Some(kek)) => {
                if wrapped_under != kek.id() {
                    return Err(SubjectError::KekMissing {
                        key_id,
                        kek_id: wrapped_under,
                    });
                }
                ExecutionKey::Open(std::sync::Arc::new(
                    kek.unwrap_key(key_id, &algorithm, &wrapped)?,
                ))
            }
            (Some(_), ..) => ExecutionKey::Erased,
        };
        keys.insert(execution, key);
    }
    Ok(keys)
}

/// The columns of a `subject_key` row a rotation reads: the key id, the
/// wrapped key with its algorithm and key-encryption key, and the sealed
/// EHR id with its algorithm.
type KeyRow = (Uuid, Vec<u8>, String, String, Vec<u8>, String);

/// Rotates the lookup key to `to` and returns the rows it re-indexed.
///
/// Under the subject-key lock in exclusive mode it names `to` in the
/// `lookup_key` row, then re-indexes every `subject_key` row under it,
/// decrypting each row's EHR id with the row's own key.
///
/// # Errors
///
/// Returns [`SubjectError::LookupKeyMissing`] when `to` is not configured,
/// [`SubjectError::KekMissing`] for a row wrapped under another
/// key-encryption key, and another [`SubjectError`] when a statement fails
/// or a key does not open; nothing is then committed.
pub async fn rotate_lookup(
    pool: &PgPool,
    lookup: &LookupKeys,
    to: &str,
    kek: &Kek,
) -> Result<u64, SubjectError> {
    let new = lookup
        .get(to)
        .map_err(|_unknown| SubjectError::LookupKeyMissing { id: to.to_owned() })?;
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SUBJECT_KEY_LOCK)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE lookup_key SET lookup_key_id = $1")
        .bind(to)
        .execute(&mut *tx)
        .await?;
    let rows: Vec<KeyRow> = sqlx::query_as(
        "SELECT key_id, wrapped_key, wrap_algorithm, kek_id, ehr_id_sealed, seal_algorithm \
         FROM subject_key ORDER BY key_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut rewritten = 0_u64;
    for (key_id, wrapped, wrap_algorithm, kek_id, sealed, seal_algorithm) in rows {
        if kek_id != kek.id() {
            return Err(SubjectError::KekMissing { key_id, kek_id });
        }
        let key = kek.unwrap_key(key_id, &wrap_algorithm, &wrapped)?;
        let ehr_id = key.open(EHR_ID_COLUMN, &seal_algorithm, &sealed)?;
        let ehr_id = std::str::from_utf8(&ehr_id).map_err(|_not_text| SubjectError::Malformed)?;
        sqlx::query(
            "UPDATE subject_key SET ehr_index = $2, lookup_key_id = $3, ehr_index_algorithm = $4 \
             WHERE key_id = $1",
        )
        .bind(key_id)
        .bind(new.index(ehr_id).as_slice())
        .bind(to)
        .bind(INDEX_ALGORITHM)
        .execute(&mut *tx)
        .await?;
        rewritten = rewritten.saturating_add(1);
    }
    tx.commit().await?;
    Ok(rewritten)
}

/// The columns of a `subject_key` row read with its EHR: the wrapped key
/// with its algorithm and key-encryption key, and the sealed EHR id with
/// its algorithm.
type KeyWithEhr = (Vec<u8>, String, String, Vec<u8>, String);

/// Returns the subject key `key_id` with the EHR id it is the key of,
/// `None` once an erasure deleted it.
///
/// A sealed record is shown to a caller only when the caller reads that
/// EHR, so a reader learns the EHR from the key alone.
///
/// # Errors
///
/// Returns [`SubjectError::KekMissing`] for a row wrapped under another
/// key-encryption key, [`SubjectError::Malformed`] for an EHR id that is
/// no text, and another [`SubjectError`] when the statement fails or the
/// key does not open.
pub async fn with_ehr<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    key_id: Uuid,
    kek: &Kek,
) -> Result<Option<(SubjectKey, String)>, SubjectError> {
    let found: Option<KeyWithEhr> = sqlx::query_as(
        "SELECT wrapped_key, wrap_algorithm, kek_id, ehr_id_sealed, seal_algorithm \
         FROM subject_key WHERE key_id = $1",
    )
    .bind(key_id)
    .fetch_optional(executor)
    .await?;
    let Some((wrapped, algorithm, wrapped_under, sealed, seal_algorithm)) = found else {
        return Ok(None);
    };
    if wrapped_under != kek.id() {
        return Err(SubjectError::KekMissing {
            key_id,
            kek_id: wrapped_under,
        });
    }
    let key = kek.unwrap_key(key_id, &algorithm, &wrapped)?;
    let ehr_id = key.open(EHR_ID_COLUMN, &seal_algorithm, &sealed)?;
    let ehr_id = String::from_utf8(ehr_id.to_vec()).map_err(|_not_text| SubjectError::Malformed)?;
    Ok(Some((key, ehr_id)))
}
