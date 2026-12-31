// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The privacy role's erasure by crypto-shredding (`docs/architecture.md`
//! section 8.5, under GDPR Art 17).
//!
//! An erasure takes the EHR id and decrypts nothing: it computes the id's
//! HMAC under every retained lookup key, finds the `subject_key` row by
//! those indexes and the work plan executions by the row's key id. In one
//! transaction it abandons the running executions with a history record
//! each, deletes the operational rows (scopes and the task plan and item
//! executions included) of every execution of the EHR, finished ones
//! included, through the row-level policies that reach only the subject
//! being erased, clears every other execution's reference to the subject's
//! decision records, destroys the key row, drains the subject's queued requests
//! and writes the erasure record, which names only the destroyed key's
//! random id. The history keeps its rows, so every chain still verifies; the
//! erasure record opens a chain of its own under the destroyed key's id,
//! which resolves to nothing. It holds the key's row first, so it takes along
//! what a writer beside it had open under the key, and no row is written
//! under the key after it. In a group execution the subject's own items
//! end as tombstones and the rest of the group runs on. A run that finds no
//! row reports [`Erasure::NoSubjectKey`], never a success. No specification
//! governs this: our own design.

use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::record_event::RecordEvent;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::history::{self, Body, EventTarget, HistoryError, Record};
use ferrotask_operator_api::settings::schema::ArtefactKind;

mod members;
pub mod settle;
use crate::privacy::{self, Journal, Origin, PrivacyError};
use crate::seal::LookupKeys;

/// The execution statuses an erasure leaves as they are: the five terminal
/// `EXECUTION_STATUS` values of the PROC 2.0.0 draft.
pub const ENDED: [&str; 5] = [
    "completed",
    "cancelled",
    "abandoned",
    "failed",
    "entered_in_error",
];

/// The comment of the status event that records an execution an erasure
/// abandoned.
pub const ABANDONED_COMMENT: &str = "abandoned by the erasure of its subject";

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
        /// The running executions it abandoned.
        abandoned: Vec<Uuid>,
        /// Every execution of the subject, whose operational rows went.
        executions: Vec<Uuid>,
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
    /// A tombstone's event could not be built.
    #[error("a tombstone's event could not be built")]
    Event(#[source] ferrotask_engine::history::EventRefusal),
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

/// The change of the `RECORD_EVENT` that abandons an execution.
#[expect(
    clippy::disallowed_types,
    reason = "EXECUTION_EVENT.change is the draft's `Any`, generated as serde_json::Value"
)]
fn abandoned_change() -> serde_json::Value {
    serde_json::json!({
        "_type": "WORK_PLAN_EXECUTION",
        "status": ExecutionStatus::Abandoned.as_str(),
    })
}

/// Appends to `instance`'s history the `RECORD_EVENT` that the erasure, an
/// engine rule, abandoned it, in the clear.
async fn abandoned(connection: &mut PgConnection, instance: Uuid) -> Result<(), ErasureError> {
    let time: String = sqlx::query_scalar(
        "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')",
    )
    .fetch_one(&mut *connection)
    .await?;
    history::append_event(
        connection,
        EventTarget {
            instance_id: instance,
            data_category: history::Category::Named(ERASURE_CATEGORY),
            subject: None,
        },
        |sequence| {
            ExecutionEvent::from(RecordEvent {
                sequence,
                time: Iso8601DateTime { value: time },
                source: EventSource::System,
                actor: None,
                reason: None,
                comment: Some(ABANDONED_COMMENT.to_owned()),
                authorisation: None,
                target: Some(instance.into()),
                change: Some(Box::new(abandoned_change())),
                cleared: None,
            })
        },
    )
    .await?;
    Ok(())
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

/// Abandons every execution under `key_id` that has not ended, with its
/// history record, and returns them in id order.
async fn abandon(connection: &mut PgConnection, key_id: Uuid) -> Result<Vec<Uuid>, ErasureError> {
    let mut ended: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE work_plan_execution SET status = 'abandoned', row_version = row_version + 1 \
         WHERE key_id = $1 AND status <> ALL($2) RETURNING execution_id",
    )
    .bind(key_id)
    .bind(ENDED.as_slice())
    .fetch_all(&mut *connection)
    .await?;
    ended.sort();
    for instance in &ended {
        abandoned(connection, *instance).await?;
    }
    Ok(ended)
}

/// Takes the subject whose key is `key_id` for `connection`'s transaction:
/// abandons its running executions and locks its key, and returns the
/// executions it abandoned, or `None` when another erasure destroyed the key
/// while this one waited for it.
async fn take(
    connection: &mut PgConnection,
    key_id: Uuid,
) -> Result<Option<Vec<Uuid>>, ErasureError> {
    sqlx::query("SELECT set_config('ferrotask.erasing_key', $1, true)")
        .bind(key_id.to_string())
        .execute(&mut *connection)
        .await?;
    // NOTE: docs/architecture.md section 8.5, "Writers and the erasure"; a writer locks an execution before its key, so the erasure does too, and abandons again what was created while it waited for the key.
    let mut abandoned = abandon(connection, key_id).await?;
    let held: bool = sqlx::query_scalar("SELECT hold_erasing_keys()")
        .fetch_one(&mut *connection)
        .await?;
    if !held {
        return Ok(None);
    }
    abandoned.extend(abandon(connection, key_id).await?);
    abandoned.sort();
    Ok(Some(abandoned))
}

/// Deletes what the store holds of the subject [`take`] took, its key and its
/// queued requests included, and returns its executions. The caller writes
/// the erasure record.
async fn shred(connection: &mut PgConnection, key_id: Uuid) -> Result<Vec<Uuid>, ErasureError> {
    let executions: Vec<Uuid> = sqlx::query_scalar(
        "SELECT execution_id FROM work_plan_execution WHERE key_id = $1 ORDER BY execution_id",
    )
    .bind(key_id)
    .fetch_all(&mut *connection)
    .await?;
    members::end(connection).await?;
    // NOTE: docs/architecture.md section 8.5; the privacy role reads none of these tables, so its row-level policies alone scope each delete to the erased subject.
    for table in [
        "timer",
        "commit_point",
        "subscription",
        "occurrence",
        "watch_reread",
        "watch",
        "worklist_item",
        "proposal",
        "hold",
        "appointment",
        "dispatch",
        "suspension",
        "change_set_member",
        "scope",
        "context_value",
        "item_execution",
        "task_plan_execution",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
            .execute(&mut *connection)
            .await?;
    }
    // NOTE: CDS 3.0.0 draft, "The evaluation service"; a hold keeps a result from the purge, never from an erasure, so no reference to one survives.
    sqlx::query("UPDATE context_value SET names_uid = NULL")
        .execute(&mut *connection)
        .await?;
    // NOTE: docs/architecture.md section 8.5: a focus's party key linked to this EHR's names the same patient, so it is shredded with it.
    sqlx::query(
        "DELETE FROM subject_key WHERE key_id = $1 \
         OR key_id IN (SELECT party_key_id FROM subject_key_link WHERE ehr_key_id = $1)",
    )
    .bind(key_id)
    .execute(&mut *connection)
    .await?;
    sqlx::query("DELETE FROM erasure_request WHERE key_id = $1")
        .bind(key_id)
        .execute(&mut *connection)
        .await?;
    Ok(executions)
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
    let Some(abandoned) = take(&mut tx, key_id).await? else {
        return Ok(Erasure::NoSubjectKey);
    };
    let executions = shred(&mut tx, key_id).await?;
    // NOTE: docs/architecture.md section 8.5; the journal's sequence lock is taken once nothing is waited for, so no other entry, a halt included, waits behind an erasure.
    privacy::requested(&mut tx, journal, key_id, Origin::PrivacyRequest).await?;
    record(&mut tx, key_id, ERASURE_EVENT, key_id).await?;
    tx.commit().await?;
    Ok(Erasure::Erased {
        key_id,
        abandoned,
        executions,
    })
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
        let taken = if held {
            take(&mut tx, key_id).await?
        } else {
            None
        };
        let outcome = if let Some(abandoned) = taken {
            let executions = shred(&mut tx, key_id).await?;
            record(&mut tx, key_id, ERASURE_EVENT, key_id).await?;
            Erasure::Erased {
                key_id,
                abandoned,
                executions,
            }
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
