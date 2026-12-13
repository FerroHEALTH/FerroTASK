// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Event subscriptions (PROC 2.0.0 draft, `subscribe`, the binding class
//! `SUBSCRIPTION` and rule R17; `docs/architecture.md` section 11.1).
//!
//! [`create`] stores a subscription with its filter, the definitions the
//! subscriber may see and its subjects, each sealed under that subject's
//! key. [`read`] reads it back, [`end`] records its end and keeps it. The
//! delivery lane takes the work in turn: [`track`] starts a delivery row
//! for every execution a live subscription matches, [`claim`] takes the
//! due rows whose execution has history past what was delivered, with that
//! history, and [`delivered`] and [`failed`] move a row on. Every event of
//! an execution reaches the endpoint in sequence order, at least once. No
//! specification governs the tables: our own design.

use openehr_base::v1_3::base_types::identification::party_ref::PartyRef;
use openehr_proc::draft::proc_2_0::execution::subscription_filter::SubscriptionFilter;
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::history::{self, HistoryError, Row, Slice};
use crate::seal::{Kek, SEAL_ALGORITHM, SealError, SubjectKey};
use crate::subject::{SubjectError, key_by_id};

/// The column a subject's `PARTY_REF` is sealed for.
const PARTY_REF_COLUMN: &str = "event_subscription_subject.party_ref_sealed";

/// The most history rows one delivery carries.
pub const ROWS_PER_DELIVERY: i64 = 100;

/// The longest wait, in seconds, between delivery attempts of one row.
const RETRY_CAP_SECONDS: f64 = 600.0;

/// A subscription step the store refused or could not take.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SubscriptionError {
    /// No subscription has the id.
    #[error("no subscription has the id")]
    NotFound,
    /// The subscription changed since the caller read it.
    #[error("the subscription changed since it was read")]
    Conflict,
    /// The subscription has already ended.
    #[error("the subscription has already ended")]
    Ended,
    /// A subject's `PARTY_REF` could not be sealed or opened.
    #[error(transparent)]
    Seal(#[from] SealError),
    /// A subject's `PARTY_REF` did not read or write as JSON.
    #[error("a subject's PARTY_REF is no JSON")]
    Malformed(#[from] serde_json::Error),
    /// A subject's key could not be read.
    #[error(transparent)]
    Subject(#[from] SubjectError),
    /// The history could not be read.
    #[error(transparent)]
    History(#[from] HistoryError),
    /// A statement failed.
    #[error("a subscription statement failed")]
    Store(#[from] sqlx::Error),
}

/// One subject of a filter: its key and its `PARTY_REF`.
#[derive(Debug)]
pub struct Subject<'a> {
    /// The key of the subject's EHR.
    pub key: &'a SubjectKey,
    /// The subject.
    pub party_ref: &'a PartyRef,
}

/// A subscription to store.
#[derive(Debug)]
pub struct NewSubscription<'a> {
    /// Its id, assigned by the service.
    pub id: Uuid,
    /// Who made it, by subject.
    pub subscriber: &'a str,
    /// The `https` URL its events are posted to.
    pub endpoint: &'a str,
    /// Its `SUBSCRIPTION_FILTER`; its `subjects` are stored apart.
    pub filter: &'a SubscriptionFilter,
    /// The definition ids the subscriber may see; `None`: every one.
    pub covered: Option<&'a [String]>,
    /// The filter's subjects.
    pub subjects: &'a [Subject<'a>],
}

/// A stored subscription.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    /// Its id.
    pub id: Uuid,
    /// Who made it.
    pub subscriber: String,
    /// The `https` URL its events are posted to.
    pub endpoint: String,
    /// Its filter, with the subjects whose keys still exist.
    pub filter: SubscriptionFilter,
    /// When it was made, RFC 3339.
    pub created: String,
    /// When it ended, RFC 3339.
    pub ended: Option<String>,
    /// Its row version.
    pub row_version: i64,
}

/// Stores `new` and returns it as stored.
///
/// # Errors
///
/// Returns [`SubscriptionError::Seal`] when a subject cannot be sealed and
/// [`SubscriptionError::Store`] when a statement fails; nothing is stored.
pub async fn create(pool: &PgPool, new: &NewSubscription<'_>) -> Result<(), SubscriptionError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO event_subscription (subscription_id, subscriber, endpoint, filter, covered) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(new.id)
    .bind(new.subscriber)
    .bind(new.endpoint)
    .bind(Json(SubscriptionFilter {
        subjects: None,
        ..new.filter.clone()
    }))
    .bind(new.covered)
    .execute(&mut *tx)
    .await?;
    for subject in new.subjects {
        let json = serde_json::to_vec(subject.party_ref)?;
        let sealed = subject.key.seal(PARTY_REF_COLUMN, &json)?;
        sqlx::query(
            "INSERT INTO event_subscription_subject \
             (subscription_id, key_id, party_ref_sealed, seal_algorithm) VALUES ($1, $2, $3, $4) \
             ON CONFLICT DO NOTHING",
        )
        .bind(new.id)
        .bind(subject.key.key_id())
        .bind(sealed)
        .bind(SEAL_ALGORITHM)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

type SubscriptionRow = (
    Uuid,
    String,
    String,
    Json<SubscriptionFilter>,
    String,
    Option<String>,
    i64,
);

/// Returns the subscription `id`, its subjects opened under `kek`.
///
/// # Errors
///
/// Returns [`SubscriptionError::Subject`] or [`SubscriptionError::Seal`]
/// when a subject's key or `PARTY_REF` does not open, and
/// [`SubscriptionError::Store`] when a statement fails.
pub async fn read(pool: &PgPool, id: Uuid, kek: &Kek) -> Result<Option<Stored>, SubscriptionError> {
    let row: Option<SubscriptionRow> = sqlx::query_as(
        "SELECT subscription_id, subscriber, endpoint, filter, \
         to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
         to_char(ended_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), row_version \
         FROM event_subscription WHERE subscription_id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some((id, subscriber, endpoint, Json(mut filter), created, ended, row_version)) = row
    else {
        return Ok(None);
    };
    let sealed: Vec<(Uuid, Vec<u8>, String)> = sqlx::query_as(
        "SELECT key_id, party_ref_sealed, seal_algorithm FROM event_subscription_subject \
         WHERE subscription_id = $1 ORDER BY key_id",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    let mut subjects = Vec::with_capacity(sealed.len());
    for (key_id, party_ref, algorithm) in sealed {
        // NOTE: docs/architecture.md section 8.5: an erased subject's key is gone, and its PARTY_REF with it.
        let Some(key) = key_by_id(pool, key_id, kek).await? else {
            continue;
        };
        let opened = key.open(PARTY_REF_COLUMN, &algorithm, &party_ref)?;
        subjects.push(serde_json::from_slice::<PartyRef>(&opened)?);
    }
    filter.subjects = (!subjects.is_empty()).then_some(subjects);
    Ok(Some(Stored {
        id,
        subscriber,
        endpoint,
        filter,
        created,
        ended,
        row_version,
    }))
}

/// Ends the subscription `id` at row version `expected`, keeping it.
///
/// # Errors
///
/// Returns [`SubscriptionError::NotFound`] for no such subscription,
/// [`SubscriptionError::Ended`] for one already ended,
/// [`SubscriptionError::Conflict`] when it changed since `expected`, and
/// [`SubscriptionError::Store`] when a statement fails.
pub async fn end(pool: &PgPool, id: Uuid, expected: i64) -> Result<(), SubscriptionError> {
    let mut tx = pool.begin().await?;
    let current: Option<(i64, bool)> = sqlx::query_as(
        "SELECT row_version, ended_at IS NOT NULL FROM event_subscription \
         WHERE subscription_id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    match current {
        None => return Err(SubscriptionError::NotFound),
        Some((version, _)) if version != expected => return Err(SubscriptionError::Conflict),
        Some((_, true)) => return Err(SubscriptionError::Ended),
        Some(_) => {}
    }
    sqlx::query(
        "UPDATE event_subscription SET ended_at = clock_timestamp(), \
         row_version = row_version + 1 WHERE subscription_id = $1",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Starts a delivery row for every execution a live subscription's filter
/// and covered definitions match and that has none yet.
///
/// The row starts after the last event recorded before the subscription
/// was made, or before `from_sequence` for the filter's one execution, so
/// a subscription delivers what happens from then on (PROC 2.0.0 draft,
/// `subscribe`).
///
/// # Errors
///
/// Returns [`SubscriptionError::Store`] when the statement fails.
pub async fn track(pool: &PgPool) -> Result<u64, SubscriptionError> {
    let done = sqlx::query(
        "INSERT INTO event_delivery (subscription_id, execution_id, delivered_seq) \
         SELECT s.subscription_id, w.execution_id, \
           CASE WHEN s.filter ? 'from_sequence' \
             THEN greatest((s.filter->>'from_sequence')::bigint - 1, 0) \
             ELSE coalesce((SELECT max(h.seq) FROM history h \
               WHERE h.instance_id = w.execution_id AND h.recorded_at < s.created_at), 0) END \
         FROM event_subscription s \
         JOIN work_plan_execution w ON true \
         JOIN artefact a ON a.content_hash = w.artefact_hash \
         WHERE s.ended_at IS NULL \
           AND (s.covered IS NULL OR a.declared_id = ANY (s.covered)) \
           AND (NOT s.filter ? 'executions' OR w.execution_id::text IN \
             (SELECT jsonb_array_elements(s.filter->'executions')->>'value')) \
           AND (NOT s.filter ? 'definitions' OR a.declared_id IN \
             (SELECT jsonb_array_elements(s.filter->'definitions')->>'value')) \
           AND (NOT EXISTS (SELECT 1 FROM event_subscription_subject t \
               WHERE t.subscription_id = s.subscription_id) \
             OR w.key_id IN (SELECT t.key_id FROM event_subscription_subject t \
               WHERE t.subscription_id = s.subscription_id)) \
         ON CONFLICT DO NOTHING",
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// One delivery the lane makes: an execution's history past what reached
/// the subscription's endpoint.
#[derive(Debug)]
pub struct Due {
    /// The subscription.
    pub subscription_id: Uuid,
    /// Its endpoint.
    pub endpoint: String,
    /// Its filter without `subjects`.
    pub filter: SubscriptionFilter,
    /// The execution.
    pub execution_id: Uuid,
    /// The history rows after the delivered sequence, in sequence order, at
    /// most [`ROWS_PER_DELIVERY`].
    pub rows: Vec<Row>,
    /// The plan item id of each item execution of the execution.
    pub items: Vec<(Uuid, String)>,
}

/// Claims up to `limit` due delivery rows of live subscriptions whose
/// execution has history past their delivered sequence, each with that
/// history read through `pool`, in `tx`, which holds them until it ends.
///
/// # Errors
///
/// Returns [`SubscriptionError::History`] for a malformed history row and
/// [`SubscriptionError::Store`] when a statement fails.
pub async fn claim(
    (tx, pool): (&mut PgConnection, &PgPool),
    limit: i64,
) -> Result<Vec<Due>, SubscriptionError> {
    let claimed: Vec<(Uuid, Uuid, i64, String, Json<SubscriptionFilter>)> = sqlx::query_as(
        "SELECT d.subscription_id, d.execution_id, d.delivered_seq, s.endpoint, s.filter \
         FROM event_delivery d \
         JOIN event_subscription s ON s.subscription_id = d.subscription_id \
         WHERE s.ended_at IS NULL AND d.next_attempt_at <= clock_timestamp() \
           AND EXISTS (SELECT 1 FROM history h \
             WHERE h.instance_id = d.execution_id AND h.seq > d.delivered_seq) \
         ORDER BY d.next_attempt_at, d.subscription_id, d.execution_id \
         LIMIT $1 FOR UPDATE OF d SKIP LOCKED",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    let mut due = Vec::with_capacity(claimed.len());
    for (subscription_id, execution_id, delivered, endpoint, Json(filter)) in claimed {
        let rows = history::slice(
            pool,
            &Slice {
                first: delivered.saturating_add(1),
                fetch: Some(ROWS_PER_DELIVERY),
                ..Slice::all(execution_id)
            },
        )
        .await?;
        let items: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT item_execution_id, item_id FROM item_execution WHERE execution_id = $1",
        )
        .bind(execution_id)
        .fetch_all(&mut *tx)
        .await?;
        due.push(Due {
            subscription_id,
            endpoint,
            filter,
            execution_id,
            rows,
            items,
        });
    }
    Ok(due)
}

/// Records that every event of the execution up to `sequence` reached the
/// subscription's endpoint.
///
/// # Errors
///
/// Returns [`SubscriptionError::Store`] when the statement fails.
pub async fn delivered(
    tx: &mut PgConnection,
    (subscription_id, execution_id): (Uuid, Uuid),
    sequence: i64,
) -> Result<(), SubscriptionError> {
    sqlx::query(
        "UPDATE event_delivery SET delivered_seq = greatest(delivered_seq, $3), attempts = 0, \
         next_attempt_at = clock_timestamp() \
         WHERE subscription_id = $1 AND execution_id = $2",
    )
    .bind(subscription_id)
    .bind(execution_id)
    .bind(sequence)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Records a delivery that was not answered `2xx`: the row waits twice as
/// long as after the last failure, up to ten minutes, and is tried again.
///
/// # Errors
///
/// Returns [`SubscriptionError::Store`] when the statement fails.
pub async fn failed(
    tx: &mut PgConnection,
    (subscription_id, execution_id): (Uuid, Uuid),
) -> Result<(), SubscriptionError> {
    sqlx::query(
        "UPDATE event_delivery SET attempts = attempts + 1, \
         next_attempt_at = clock_timestamp() + make_interval(secs => \
           least($3::double precision, power(2, least(attempts, 10)))) \
         WHERE subscription_id = $1 AND execution_id = $2",
    )
    .bind(subscription_id)
    .bind(execution_id)
    .bind(RETRY_CAP_SECONDS)
    .execute(&mut *tx)
    .await?;
    Ok(())
}
