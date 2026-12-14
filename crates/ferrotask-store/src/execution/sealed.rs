// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The keys an execution's rows are sealed under, and the item executions
//! read with the keys a caller opened. No specification governs the store:
//! our own design.

use super::{ExecutionError, Stored, item_from_row, item_rows};
use std::collections::{BTreeMap, BTreeSet};

use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::seal::SubjectKey;

/// Returns the keys the records of `execution_id` are sealed under.
///
/// They are the work plan execution's, `None` when it is in the clear, and
/// each item execution's.
///
/// # Errors
///
/// Returns [`ExecutionError::Unknown`] for no such execution and
/// [`ExecutionError::Store`] when a read fails.
pub async fn sealing_keys(
    conn: &mut PgConnection,
    execution_id: Uuid,
) -> Result<(Option<Uuid>, BTreeSet<Uuid>), ExecutionError> {
    let own: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT key_id FROM work_plan_execution WHERE execution_id = $1")
            .bind(execution_id)
            .fetch_optional(&mut *conn)
            .await?;
    let own = own.ok_or(ExecutionError::Unknown)?;
    let items: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT key_id FROM item_execution \
         WHERE execution_id = $1 AND key_id IS NOT NULL ORDER BY key_id",
    )
    .bind(execution_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok((own, items.into_iter().collect()))
}

/// Returns the key the item execution `item_execution_id` opens under: its
/// own, else its work plan execution's, `None` when both are in the clear.
///
/// # Errors
///
/// Returns [`ExecutionError::Unknown`] for no such item execution and
/// [`ExecutionError::Store`] when the read fails.
pub async fn item_key(
    conn: &mut PgConnection,
    item_execution_id: Uuid,
) -> Result<Option<Uuid>, ExecutionError> {
    let found: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT coalesce(i.key_id, w.key_id) FROM item_execution i \
         JOIN work_plan_execution w ON w.execution_id = i.execution_id \
         WHERE i.item_execution_id = $1",
    )
    .bind(item_execution_id)
    .fetch_optional(conn)
    .await?;
    found.ok_or(ExecutionError::Unknown)
}

/// Reads the item executions of `execution_id` as [`super::items`] does, opening
/// each sealed record with the key of `keys` it is sealed under.
///
/// A record sealed under a key `keys` does not hold is left out.
///
/// # Errors
///
/// Returns [`ExecutionError::Inconsistent`] when a record disagrees with
/// its columns, and another [`ExecutionError`] when a read fails.
pub async fn items_opened(
    conn: &mut PgConnection,
    execution_id: Uuid,
    keys: &BTreeMap<Uuid, SubjectKey>,
) -> Result<Vec<Stored<ItemExecution>>, ExecutionError> {
    let rows = item_rows(conn, execution_id).await?;
    let mut opened = Vec::with_capacity(rows.len());
    for row in rows {
        // NOTE: docs/architecture.md section 11.1: a record whose patient the caller does not read is absent from its answer.
        let key = match row.5 {
            Some(key_id) => match keys.get(&key_id) {
                Some(key) => Some(key),
                None => continue,
            },
            None => None,
        };
        opened.push(item_from_row(row, key)?);
    }
    Ok(opened)
}
