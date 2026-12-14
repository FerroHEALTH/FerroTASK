// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The write of one item execution's row: its record, sealed or clear, and
//! the columns the store reads beside it, the worklist's among them
//! (`docs/architecture.md` sections 7.7 and 8.1). No specification governs
//! the store: our own design.

use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use super::codec::{Encoded, encode};
use super::expected::Expected;
use super::head::{ItemHead, item_head, names_a_patient};
use super::write::{Opening, Scoping, ended};
use super::{ExecutionError, ITEM_COLUMN, Write, uuid};
use crate::keys::Sealing;
use crate::scope::ScopeKind;
use crate::seal::Column;
use crate::transition::Recording;

/// Inserts the item execution `id` of `execution_id` in the plan execution
/// `plan_execution`, returning the rows inserted: none when the plan
/// execution is not one of `execution_id`.
async fn insert_item(
    tx: &mut PgConnection,
    id: Uuid,
    execution_id: Uuid,
    plan_execution: Uuid,
    head: &ItemHead<'_>,
    encoded: &Encoded,
    listed: &crate::worklist::TaskColumns,
) -> Result<u64, ExecutionError> {
    let inserted = crate::worklist::bind_task_columns(
        sqlx::query(
            "INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, \
             is_group, item_id, execution_number, parent, retry_of, state, key_id, record, \
             record_sealed, seal_algorithm, owner_index, owner_ref_index, focus_index, \
             index_algorithm, priority_code, priority_rank, due_second, due_nanosecond, \
             due_unread, available_second, available_nanosecond, available_unread) \
             SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::json, $12, $13, $14, $15, \
             $16, $17, $18, $19, $20, $21, $22, $23, $24, $25 \
             WHERE EXISTS (SELECT FROM task_plan_execution \
               WHERE plan_execution_id = $3 AND execution_id = $2)",
        )
        .bind(id)
        .bind(execution_id)
        .bind(plan_execution)
        .bind(head.is_group)
        .bind(head.item_id)
        .bind(head.execution_number)
        .bind(head.parent.map(uuid).transpose()?)
        .bind(head.retry_of.map(uuid).transpose()?)
        .bind(head.state.as_str())
        .bind(encoded.key_id)
        .bind(encoded.clear.as_deref())
        .bind(encoded.sealed.as_deref())
        .bind(encoded.seal_algorithm),
        listed,
    )
    .execute(&mut *tx)
    .await?;
    Ok(inserted.rows_affected())
}

pub(super) async fn write_item(
    tx: &mut PgConnection,
    execution_id: Uuid,
    item: Write<'_, ItemExecution>,
    recording: Recording<'_>,
    expected: &mut Expected,
    scoping: &mut Scoping,
) -> Result<(), ExecutionError> {
    let (record, row_version) = match item {
        Write::New(record) => (record, None),
        Write::Changed {
            record,
            row_version,
        } => (record, Some(row_version)),
    };
    let head = item_head(record);
    let id = uuid(head.uid)?;
    let plan_execution = uuid(head.plan_execution)?;
    let sealing = crate::keys::sealing(tx, record, recording).await?;
    let encoded = encode(
        record,
        names_a_patient(record),
        Column::row(ITEM_COLUMN, id),
        sealing.key(),
    )?;
    let listed = crate::worklist::task_columns(record, encoded.key_id.and(sealing.key()))?;
    if let Sealing::Patient(key) = sealing {
        expected.patients.insert(id, key);
    }
    let Some(row_version) = row_version else {
        let inserted = insert_item(
            tx,
            id,
            execution_id,
            plan_execution,
            &head,
            &encoded,
            &listed,
        )
        .await?;
        if inserted != 1 {
            return Err(ExecutionError::Foreign);
        }
        expected.stores(record, true)?;
        scoping.opens.push(Opening {
            record: id,
            kind: if head.is_group {
                ScopeKind::Group
            } else {
                ScopeKind::TaskExecution
            },
            enclosing: head.parent.map(uuid).transpose()?.unwrap_or(plan_execution),
        });
        if ended(head.state.as_str()) {
            scoping.ends.push(id);
        }
        return Ok(());
    };
    let state: Option<String> = sqlx::query_scalar(
        "SELECT state FROM item_execution \
         WHERE item_execution_id = $1 AND execution_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(execution_id)
    .fetch_optional(&mut *tx)
    .await?;
    let state = state.ok_or(ExecutionError::Unknown)?;
    let updated = crate::worklist::bind_task_columns(
        sqlx::query(
            "UPDATE item_execution SET state = $2, key_id = $3, record = $4::json, \
             record_sealed = $5, seal_algorithm = $6, row_version = row_version + 1, \
             owner_index = $8, owner_ref_index = $9, focus_index = $10, index_algorithm = $11, \
             priority_code = $12, priority_rank = $13, due_second = $14, due_nanosecond = $15, \
             due_unread = $16, available_second = $17, available_nanosecond = $18, \
             available_unread = $19 \
             WHERE item_execution_id = $1 AND row_version = $7",
        )
        .bind(id)
        .bind(head.state.as_str())
        .bind(encoded.key_id)
        .bind(encoded.clear)
        .bind(encoded.sealed)
        .bind(encoded.seal_algorithm)
        .bind(row_version),
        &listed,
    )
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(ExecutionError::Conflict);
    }
    expected.stores(record, false)?;
    if state != head.state.as_str() {
        expected
            .moved
            .push((id, state, head.state.as_str().to_owned()));
    }
    Ok(())
}
