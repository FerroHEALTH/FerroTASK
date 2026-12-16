// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The cancellations a dispatch owes its system once its task ends, and
//! their delivery (`docs/architecture.md` section 7.6).

use super::{DispatchError, OpenDispatch, Row, Sender};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// Records a cancellation owed to the target of each dispatch whose
/// `DISPATCH_EVENT` of kind `cancel_sent` is among `events`, in the
/// transaction that records it; the delivery lane takes it from there.
///
/// # Errors
///
/// Returns the statement's error.
pub(crate) async fn owe_cancellations(
    tx: &mut PgConnection,
    events: &[ferrotask_engine::history::Pending],
) -> Result<(), sqlx::Error> {
    use openehr_proc::draft::proc_2_0::history::dispatch_kind::DispatchKind;
    use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
    let owed: Vec<Uuid> = events
        .iter()
        .filter_map(|pending| match pending.event() {
            ExecutionEvent::DispatchEvent(event) if event.kind == DispatchKind::CancelSent => {
                // NOTE: docs/architecture.md section 7.6: FerroTASK issues every correlation id as a UUID, so another names no dispatch of its own.
                Uuid::try_parse(&event.correlation_id).ok()
            }
            _ => None,
        })
        .collect();
    if owed.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE dispatch SET cancel_state = 'owed', cancel_next_at = clock_timestamp() \
         WHERE correlation_id = ANY($1) AND cancel_state IS NULL",
    )
    .bind(&owed)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// A cancellation owed to a dispatch's target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwedCancellation {
    /// The dispatch's correlation id.
    pub correlation_id: Uuid,
    /// Who the dispatch went to, and so who the cancellation goes to.
    pub sender: Sender,
}

/// Claims up to `limit` owed cancellations that are due, in `tx`, which
/// holds them until it ends.
///
/// # Errors
///
/// Returns [`DispatchError::Store`] when the read fails, and
/// [`DispatchError::Execution`] for a row that names no one target.
pub async fn owed(
    tx: &mut PgConnection,
    limit: i64,
) -> Result<Vec<OwedCancellation>, DispatchError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT correlation_id, execution_id, task_execution_id, service, operation, \
         organisation_namespace, organisation_id FROM dispatch \
         WHERE cancel_state = 'owed' AND cancel_next_at <= clock_timestamp() \
         ORDER BY cancel_next_at LIMIT $1 FOR UPDATE SKIP LOCKED",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    rows.into_iter()
        .map(|row| {
            OpenDispatch::try_from(row).map(|dispatch| OwedCancellation {
                correlation_id: dispatch.correlation_id,
                sender: dispatch.sender,
            })
        })
        .collect()
}

/// Records that the cancellation of the dispatch `correlation_id` reached
/// its target.
///
/// # Errors
///
/// Returns [`DispatchError::Store`] when the statement fails.
pub async fn cancellation_delivered(
    tx: &mut PgConnection,
    correlation_id: Uuid,
) -> Result<(), DispatchError> {
    sqlx::query(
        "UPDATE dispatch SET cancel_state = 'delivered', cancel_next_at = NULL, \
         cancel_failure = NULL WHERE correlation_id = $1 AND cancel_state = 'owed'",
    )
    .bind(correlation_id)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Records an attempt to deliver the cancellation of `correlation_id` that
/// failed with `failure`: it waits twice as long as after the last failure,
/// up to ten minutes, and is tried again.
///
/// # Errors
///
/// Returns [`DispatchError::Store`] when the statement fails.
pub async fn cancellation_failed(
    tx: &mut PgConnection,
    correlation_id: Uuid,
    failure: &str,
) -> Result<(), DispatchError> {
    sqlx::query(
        "UPDATE dispatch SET cancel_attempts = cancel_attempts + 1, cancel_failure = $2, \
         cancel_next_at = clock_timestamp() + make_interval(secs => \
           least(600, power(2, least(cancel_attempts, 10)))) \
         WHERE correlation_id = $1 AND cancel_state = 'owed'",
    )
    .bind(correlation_id)
    .bind(failure)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Returns who the dispatch `correlation_id` went to, open or closed.
///
/// # Errors
///
/// Returns [`DispatchError::Store`] when the read fails, and
/// [`DispatchError::Execution`] for a row that names no one target.
pub async fn sent_to(pool: &PgPool, correlation_id: Uuid) -> Result<Option<Sender>, DispatchError> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT correlation_id, execution_id, task_execution_id, service, operation, \
         organisation_namespace, organisation_id FROM dispatch WHERE correlation_id = $1",
    )
    .bind(correlation_id)
    .fetch_optional(pool)
    .await?;
    Ok(row
        .map(OpenDispatch::try_from)
        .transpose()?
        .map(|dispatch| dispatch.sender))
}
