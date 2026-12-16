// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The chain's append steps: the next sequence number and hash, the row
//! insert, and the segment an event is written into.

use super::{APPEND_LOCK, Body, Head, HistoryError, Record, SEGMENT_EVENTS, last};
use crate::chain::{self, HASH_LEN, HashAlgorithm, Link, ORIGIN};
use crate::clock;
use sqlx::PgConnection;
use uuid::Uuid;

/// Puts row `seq` of `instance_id` in its segment, opening and closing
/// segments as the draft's rule 2 says.
pub(super) async fn segment(
    tx: &mut PgConnection,
    instance_id: Uuid,
    seq: i64,
    ends: bool,
) -> Result<(), HistoryError> {
    let open: Option<(Uuid, i64)> = sqlx::query_as(
        "SELECT segment_id, first_seq FROM history_segment \
         WHERE instance_id = $1 AND last_seq IS NULL",
    )
    .bind(instance_id)
    .fetch_optional(&mut *tx)
    .await?;
    let current = match open {
        Some((segment_id, first_seq)) if seq.checked_sub(first_seq) == Some(SEGMENT_EVENTS) => {
            close(tx, segment_id, seq - 1, false).await?;
            open_segment(tx, instance_id, seq, Some(segment_id)).await?
        }
        Some((segment_id, first_seq)) if first_seq <= seq => segment_id,
        Some(_) => return Err(HistoryError::Segment { seq }),
        None => {
            let last: Option<(Uuid, i64)> = sqlx::query_as(
                "SELECT segment_id, last_seq FROM history_segment \
                 WHERE instance_id = $1 ORDER BY first_seq DESC LIMIT 1",
            )
            .bind(instance_id)
            .fetch_optional(&mut *tx)
            .await?;
            match last {
                None if seq == ORIGIN => open_segment(tx, instance_id, seq, None).await?,
                Some((segment_id, last_seq)) if last_seq.checked_add(1) == Some(seq) => {
                    open_segment(tx, instance_id, seq, Some(segment_id)).await?
                }
                _ => return Err(HistoryError::Segment { seq }),
            }
        }
    };
    if ends {
        close(tx, current, seq, true).await?;
    }
    Ok(())
}

async fn open_segment(
    tx: &mut PgConnection,
    instance_id: Uuid,
    first_seq: i64,
    previous: Option<Uuid>,
) -> Result<Uuid, HistoryError> {
    Ok(sqlx::query_scalar(
        "INSERT INTO history_segment (segment_id, instance_id, first_seq, previous_segment) \
         VALUES (gen_random_uuid(), $1, $2, $3) RETURNING segment_id",
    )
    .bind(instance_id)
    .bind(first_seq)
    .bind(previous)
    .fetch_one(&mut *tx)
    .await?)
}

async fn close(
    tx: &mut PgConnection,
    segment_id: Uuid,
    last_seq: i64,
    ends: bool,
) -> Result<(), HistoryError> {
    sqlx::query(
        "UPDATE history_segment SET last_seq = $2, ends_execution = $3 WHERE segment_id = $1",
    )
    .bind(segment_id)
    .bind(last_seq)
    .bind(ends)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Takes the append lock of `instance_id` and returns the next row's
/// sequence number and the previous row's chain hash.
pub(super) async fn next(
    tx: &mut PgConnection,
    instance_id: Uuid,
) -> Result<(i64, Option<[u8; HASH_LEN]>), HistoryError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::text))")
        .bind(APPEND_LOCK)
        .bind(instance_id)
        .execute(&mut *tx)
        .await?;
    following(tx, instance_id).await
}

/// Takes the append lock of the work plan execution `instance_id` as
/// [`next`] does and returns, beside what [`next`] returns, the data
/// category the execution's events are retained as, read in the lock's own
/// statement.
pub(super) async fn next_of_execution(
    tx: &mut PgConnection,
    instance_id: Uuid,
) -> Result<(i64, Option<[u8; HASH_LEN]>, String), HistoryError> {
    let category: Option<String> = sqlx::query_scalar(
        "SELECT (SELECT data_category FROM work_plan_execution WHERE execution_id = $2) \
         FROM pg_advisory_xact_lock($1, hashtext($2::text))",
    )
    .bind(APPEND_LOCK)
    .bind(instance_id)
    .fetch_one(&mut *tx)
    .await?;
    let category = category.ok_or(HistoryError::NoExecution)?;
    let (seq, prev_hash) = following(tx, instance_id).await?;
    Ok((seq, prev_hash, category))
}

/// The next row's sequence number of `instance_id` and the previous row's
/// chain hash, under the append lock the caller holds.
async fn following(
    tx: &mut PgConnection,
    instance_id: Uuid,
) -> Result<(i64, Option<[u8; HASH_LEN]>), HistoryError> {
    Ok(match last(tx, instance_id).await? {
        Some(head) => (
            head.seq.checked_add(1).ok_or(HistoryError::Exhausted)?,
            Some(head.chain_hash),
        ),
        None => (ORIGIN, None),
    })
}

/// Inserts `record` as row `seq` of `instance_id`'s chain after `prev_hash`.
pub(super) async fn insert(
    tx: &mut PgConnection,
    instance_id: Uuid,
    seq: i64,
    prev_hash: Option<[u8; HASH_LEN]>,
    record: &Record,
) -> Result<Head, HistoryError> {
    let recorded_at_micros = clock::now(&mut *tx).await?.as_microsecond();
    let (key_id, seal_algorithm, body) = match &record.body {
        Body::Clear(bytes) => (None, None, bytes.as_slice()),
        Body::Sealed {
            key_id,
            seal_algorithm,
            ciphertext,
        } => (Some(*key_id), Some(*seal_algorithm), ciphertext.as_slice()),
    };
    let algorithm = HashAlgorithm::Sha256.id();
    let link = Link {
        hash_algorithm: algorithm,
        instance_id: *instance_id.as_bytes(),
        seq,
        prev_hash,
        event_kind: &record.event_kind,
        recorded_at_micros,
        artefact_kind: record.artefact_kind.name(),
        data_category: &record.data_category,
        key_id: key_id.map(|key| *key.as_bytes()),
        seal_algorithm,
        body,
    };
    let chain_hash = chain::hash(&link)?;
    sqlx::query(
        "INSERT INTO history (instance_id, seq, event_kind, recorded_at, artefact_kind, \
         data_category, key_id, seal_algorithm, body, prev_hash, chain_hash, hash_algorithm) \
         VALUES ($1, $2, $3, 'epoch'::timestamptz + $4 * interval '1 microsecond', \
         $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(instance_id)
    .bind(seq)
    .bind(&record.event_kind)
    .bind(recorded_at_micros)
    .bind(record.artefact_kind.name())
    .bind(&record.data_category)
    .bind(key_id)
    .bind(seal_algorithm)
    .bind(body)
    .bind(prev_hash.as_ref().map(<[u8; HASH_LEN]>::as_slice))
    .bind(chain_hash.as_slice())
    .bind(algorithm)
    .execute(&mut *tx)
    .await?;
    Ok(Head { seq, chain_hash })
}
