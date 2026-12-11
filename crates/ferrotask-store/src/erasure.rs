// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The privacy role's erasure by crypto-shredding (`docs/architecture.md`
//! section 8.5, under GDPR Art 17).
//!
//! An erasure takes the EHR id and decrypts nothing: it computes the id's
//! HMAC under every retained lookup key, finds the `subject_key` row by
//! those indexes and the instances by the row's key id. In one transaction
//! it abandons the running instances with a history record each, deletes
//! the operational rows (scopes included) of every instance of the EHR, finished ones
//! included, through the row-level policies that reach only the subject
//! being erased, destroys the key row, drains the subject's queued requests
//! and writes the erasure record, which names only the destroyed key's
//! random id. The history keeps its rows, so every chain still verifies; the
//! erasure record opens a chain of its own under the destroyed key's id,
//! which resolves to nothing. A run that finds no row reports
//! [`Erasure::NoSubjectKey`], never a success. No specification governs
//! this: our own design.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::history::{self, ArtefactKind, Body, HistoryError, Record};
use crate::privacy::{self, Journal, Origin, PrivacyError};
use crate::seal::LookupKeys;

/// The plan states an erasure leaves as they are: a plan that has ended.
const ENDED: [&str; 3] = ["completed", "cancelled", "abandoned"];

/// The event kind of an instance's record that an erasure abandoned it.
pub const ABANDONED_EVENT: &str = "plan_abandoned_by_erasure";

/// The event kind of the erasure record.
pub const ERASURE_EVENT: &str = "erasure";

/// The data category the erasure's history records follow.
pub const ERASURE_CATEGORY: &str = "erasure";

/// The outcome of one erasure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Erasure {
    /// The subject's key is destroyed.
    Erased {
        /// The destroyed key's random id.
        key_id: Uuid,
        /// The running instances it abandoned.
        abandoned: Vec<Uuid>,
        /// Every instance of the subject, whose operational rows went.
        instances: Vec<Uuid>,
    },
    /// No `subject_key` row was found: nothing was erased.
    NoSubjectKey,
}

/// An erasure that failed; its transaction then commits nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ErasureError {
    /// A statement failed.
    #[error("an erasure statement failed")]
    Store(#[from] sqlx::Error),
    /// A history record could not be written.
    #[error("an erasure's history record could not be written")]
    History(#[from] HistoryError),
    /// The erasure record could not be written.
    #[error("the erasure record could not be encoded")]
    Encode(#[from] serde_json::Error),
    /// No lookup key is configured, so no EHR id can be found.
    #[error("no lookup key is configured")]
    NoLookupKey,
    /// The privacy journal refused the request, which refuses the erasure.
    #[error(transparent)]
    Journal(#[from] PrivacyError),
}

/// The body of the erasure record and of an abandonment record.
#[derive(serde::Serialize)]
struct ErasureBody {
    destroyed_key_id: Uuid,
}

/// Appends one erasure history record of `event_kind` to `instance`'s chain.
async fn record(
    connection: &mut PgConnection,
    instance: Uuid,
    event_kind: &str,
    key_id: Uuid,
) -> Result<(), ErasureError> {
    let body = serde_json::to_vec(&ErasureBody {
        destroyed_key_id: key_id,
    })?;
    history::append(
        connection,
        instance,
        &Record {
            event_kind: event_kind.to_owned(),
            artefact_kind: ArtefactKind::Tp,
            data_category: ERASURE_CATEGORY.to_owned(),
            body: Body::Clear(body),
        },
    )
    .await?;
    Ok(())
}

/// Erases the subject whose key is `key_id` inside `connection`'s
/// transaction.
async fn erase_key(connection: &mut PgConnection, key_id: Uuid) -> Result<Erasure, ErasureError> {
    sqlx::query("SELECT set_config('ferrotask.erasing_key', $1, true)")
        .bind(key_id.to_string())
        .execute(&mut *connection)
        .await?;
    let instances: Vec<Uuid> = sqlx::query_scalar(
        "SELECT instance_id FROM plan_instance WHERE key_id = $1 ORDER BY instance_id",
    )
    .bind(key_id)
    .fetch_all(&mut *connection)
    .await?;
    let abandoned: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE plan_instance SET plan_state = 'abandoned' \
         WHERE key_id = $1 AND plan_state <> ALL($2) RETURNING instance_id",
    )
    .bind(key_id)
    .bind(ENDED.as_slice())
    .fetch_all(&mut *connection)
    .await?;
    let mut abandoned = abandoned;
    abandoned.sort();
    for instance in &abandoned {
        record(connection, *instance, ABANDONED_EVENT, key_id).await?;
    }
    // NOTE: docs/architecture.md section 8.5; the privacy role reads none of these tables, so its row-level policies alone scope each delete to the erased subject.
    for table in [
        "task_state",
        "timer",
        "commit_point",
        "subscription",
        "worklist_item",
        "worklist_priority",
        "proposal",
        "hold",
        "scope",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
            .execute(&mut *connection)
            .await?;
    }
    sqlx::query("DELETE FROM subject_key WHERE key_id = $1")
        .bind(key_id)
        .execute(&mut *connection)
        .await?;
    sqlx::query("DELETE FROM erasure_request WHERE key_id = $1")
        .bind(key_id)
        .execute(&mut *connection)
        .await?;
    record(connection, key_id, ERASURE_EVENT, key_id).await?;
    Ok(Erasure::Erased {
        key_id,
        abandoned,
        instances,
    })
}

/// Erases the subject of `ehr_id`, found by its HMAC under every lookup key
/// of `lookup`; it holds no key-encryption key and decrypts nothing.
///
/// The privacy-role request is journalled under `journal` in the erasure's
/// own transaction, naming only the subject's random key id.
///
/// # Errors
///
/// Returns [`ErasureError::NoLookupKey`] for an empty ring,
/// [`ErasureError::Journal`] when the journal refuses the request, and
/// another [`ErasureError`] when a statement fails; nothing is then
/// committed.
pub async fn erase_ehr(
    pool: &PgPool,
    ehr_id: &str,
    lookup: &LookupKeys,
    journal: Journal<'_>,
) -> Result<Erasure, ErasureError> {
    if lookup.is_empty() {
        return Err(ErasureError::NoLookupKey);
    }
    let mut tx = pool.begin().await?;
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT key_id FROM subject_key WHERE ehr_index = ANY($1)")
            .bind(lookup.indexes(ehr_id))
            .fetch_optional(&mut *tx)
            .await?;
    let Some(key_id) = found else {
        return Ok(Erasure::NoSubjectKey);
    };
    privacy::request(&mut tx, journal, key_id, Origin::PrivacyRequest).await?;
    let erasure = erase_key(&mut tx, key_id).await?;
    tx.commit().await?;
    Ok(erasure)
}

/// Drains the erasure queue, oldest request first, one transaction per
/// subject, and returns each request's subject key id with its outcome.
///
/// # Errors
///
/// Returns [`ErasureError`] when a statement fails; the subjects erased
/// before it stay erased.
pub async fn erase_pending(pool: &PgPool) -> Result<Vec<(Uuid, Erasure)>, ErasureError> {
    let keys: Vec<Uuid> = sqlx::query_scalar(
        "SELECT key_id FROM erasure_request GROUP BY key_id ORDER BY min(request_id)",
    )
    .fetch_all(pool)
    .await?;
    let mut outcomes = Vec::with_capacity(keys.len());
    for key_id in keys {
        let mut tx = pool.begin().await?;
        let held: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM subject_key WHERE key_id = $1)")
                .bind(key_id)
                .fetch_one(&mut *tx)
                .await?;
        let outcome = if held {
            erase_key(&mut tx, key_id).await?
        } else {
            sqlx::query("DELETE FROM erasure_request WHERE key_id = $1")
                .bind(key_id)
                .execute(&mut *tx)
                .await?;
            Erasure::NoSubjectKey
        };
        tx.commit().await?;
        outcomes.push((key_id, outcome));
    }
    Ok(outcomes)
}
