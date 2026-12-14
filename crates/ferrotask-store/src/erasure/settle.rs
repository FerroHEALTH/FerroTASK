// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The step after an erasure ended a group member: the engine's own rules
//! run for the member's place as after any move, so the group's aggregate
//! state follows (`docs/architecture.md` section 8.5).
//!
//! The erasure runs under the privacy role, which neither reads the other
//! patients' records nor moves them, so it only queues each member it
//! ended (`erased_member`); `serve`'s scheduler takes each one here, under
//! the application role and the service identity. No specification governs
//! this: our own design.

use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::phase::Place;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::ExecutionError;
use crate::executor::ExecutorError;
use crate::transition::Recording;
use crate::unit::Unit;

/// A group member an erasure ended, queued for the step after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Erased {
    /// The member's item execution.
    pub item_execution_id: Uuid,
    /// Its work plan execution.
    pub execution_id: Uuid,
}

/// Takes up to `limit` queued members under a lock in `tx`, oldest first,
/// skipping those another replica holds.
///
/// # Errors
///
/// Returns [`sqlx::Error`] when the statement fails.
pub async fn due(tx: &mut PgConnection, limit: i64) -> Result<Vec<Erased>, sqlx::Error> {
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT item_execution_id, execution_id FROM erased_member \
         ORDER BY erased_at, item_execution_id LIMIT $1 FOR UPDATE SKIP LOCKED",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(item_execution_id, execution_id)| Erased {
            item_execution_id,
            execution_id,
        })
        .collect())
}

/// Runs the step after `erased`'s end in `tx` at `now`, resolving what it
/// reaches through `cdr`, and takes it off the queue; returns how many
/// tasks the step moved.
///
/// # Errors
///
/// Returns [`ExecutorError`] for a step the engine cannot take or a read
/// or write that fails; the caller rolls the transaction back and the
/// member stays queued.
pub async fn member<C: CdrPort + Sync>(
    tx: &mut PgConnection,
    cdr: &C,
    erased: Erased,
    now: &jiff::ZonedDateTime,
    recording: Recording<'_>,
) -> Result<usize, ExecutorError> {
    let place: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT plan_execution_id, parent FROM item_execution WHERE item_execution_id = $1",
    )
    .bind(erased.item_execution_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ExecutionError::from)?;
    sqlx::query("DELETE FROM erased_member WHERE item_execution_id = $1")
        .bind(erased.item_execution_id)
        .execute(&mut *tx)
        .await
        .map_err(ExecutionError::from)?;
    // NOTE: docs/architecture.md section 8.5: a member whose execution a later erasure or retention removed has no group left to step.
    let Some((plan_execution, parent)) = place else {
        return Ok(0);
    };
    let plan_execution = HierObjectId::from(plan_execution);
    let parent = parent.map(HierObjectId::from);
    let mut unit = Unit::new(tx);
    let moved = crate::advance::after(
        &mut unit,
        cdr,
        erased.execution_id,
        Place {
            plan_execution: &plan_execution,
            parent: parent.as_ref(),
        },
        now,
        recording,
    )
    .await?;
    crate::executor::task::after_moves(&mut unit, cdr, erased.execution_id, moved, now, recording)
        .await
}
