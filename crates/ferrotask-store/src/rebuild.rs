// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution records rebuilt from the stored history (PROC 2.0.0 draft,
//! "History model", rules 5 and 6).
//!
//! [`rebuilt`] reads a work plan execution's history rows, opens each one
//! sealed under a patient's key, and hands the events to
//! [`ferrotask_engine::history::read::Rebuilt`], the engine's one fold for
//! every record class. A row sealed under a key an erasure destroyed stays
//! unreadable by design; the erasure's own event, in the clear, carries the
//! whole tombstone it leaves (`docs/architecture.md` section 8.5). No
//! specification governs the store: our own design.

use ferrotask_engine::history::read::Rebuilt;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::ExecutionError;
use crate::history::{self, BODY_COLUMN};
use crate::keys::Keys;
use crate::seal::SealError;
use crate::subject::SubjectError;

/// A rebuild that could not read the history.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RebuildError {
    /// A statement failed.
    #[error("a history statement failed")]
    Store(#[from] sqlx::Error),
    /// A patient's key could not be opened.
    #[error("a patient's key could not be opened")]
    Keys(#[source] Box<ExecutionError>),
    /// The erased keys could not be read.
    #[error("the erased keys could not be read")]
    Subject(#[from] SubjectError),
    /// A row is sealed under a live key the caller did not give.
    #[error("history row {seq} is sealed under a key that was not given")]
    Unsealed {
        /// The row's sequence number.
        seq: i64,
    },
    /// A sealed row did not open.
    #[error("history row {seq} did not open")]
    Seal {
        /// The row's sequence number.
        seq: i64,
        /// Why it did not open.
        #[source]
        source: SealError,
    },
    /// A row's body is no event of its kind.
    #[error("history row {seq} is no event of its kind")]
    Decode {
        /// The row's sequence number.
        seq: i64,
        /// Why it does not decode.
        #[source]
        source: serde_json::Error,
    },
}

/// Rebuilds the records of the work plan execution `execution_id` from its
/// history up to and including the sequence number `up_to`, or all of it,
/// opening sealed rows with `keys`.
///
/// # Errors
///
/// Returns the [`RebuildError`] of a row that cannot be read: a statement
/// that fails, a row sealed under a live key `keys` does not hold, a seal
/// that does not open and a body that is no event.
pub async fn rebuilt(
    conn: &mut PgConnection,
    execution_id: Uuid,
    keys: impl Into<Keys<'_>>,
    up_to: Option<i64>,
) -> Result<Rebuilt, RebuildError> {
    let events = events(conn, execution_id, keys, Read { kind: None, up_to }).await?;
    Ok(Rebuilt::of(&events, None))
}

/// A history row as [`events`] reads it: its sequence number, event class,
/// sealing key and algorithm, and body.
type Row = (i64, String, Option<Uuid>, Option<String>, Vec<u8>);

/// Which history rows [`events`] reads.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Read<'a> {
    /// Only the rows of this event class, or every class.
    pub(crate) kind: Option<&'a str>,
    /// Only the rows up to and including this sequence number, or every row.
    pub(crate) up_to: Option<i64>,
}

/// Reads the events of the history of `execution_id` that `read` selects, in
/// sequence order, opening sealed rows with `keys` and passing over a row an
/// erasure shredded.
///
/// # Errors
///
/// Returns the [`RebuildError`] of a row that cannot be read: a statement
/// that fails, a row sealed under a live key `keys` does not hold, a seal
/// that does not open and a body that is no event.
pub(crate) async fn events(
    conn: &mut PgConnection,
    execution_id: Uuid,
    keys: impl Into<Keys<'_>>,
    read: Read<'_>,
) -> Result<Vec<ExecutionEvent>, RebuildError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT seq, event_kind, key_id, seal_algorithm, body FROM history \
         WHERE instance_id = $1 AND ($2::text IS NULL OR event_kind = $2) \
         AND ($3::bigint IS NULL OR seq <= $3) ORDER BY seq",
    )
    .bind(execution_id)
    .bind(read.kind)
    .bind(read.up_to)
    .fetch_all(&mut *conn)
    .await?;
    let sealed: Vec<Uuid> = rows.iter().filter_map(|row| row.2).collect();
    let opened = keys
        .into()
        .open(conn, sealed.iter().copied())
        .await
        .map_err(|error| RebuildError::Keys(Box::new(error)))?;
    let erased = crate::subject::erased(&mut *conn, &sealed).await?;
    let mut events = Vec::with_capacity(rows.len());
    for (seq, kind, key_id, algorithm, body) in rows {
        let body = match (key_id, algorithm) {
            // NOTE: docs/architecture.md section 8.5: a row sealed under an erased subject's key is shredded by design.
            (Some(key_id), Some(_)) if erased.contains(&key_id) => continue,
            (Some(key_id), Some(algorithm)) => opened
                .get(Some(key_id))
                .ok_or(RebuildError::Unsealed { seq })?
                .open(BODY_COLUMN, &algorithm, &body)
                .map_err(|source| RebuildError::Seal { seq, source })?
                .to_vec(),
            _ => body,
        };
        events.extend(
            history::decode(&kind, &body).map_err(|source| RebuildError::Decode { seq, source })?,
        );
    }
    Ok(events)
}
