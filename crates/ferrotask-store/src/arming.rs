// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timers a reach arms (PROC 2.0.0 draft, "Timing and events", Arming).
//!
//! Each is armed in the live scope of the record that holds it, in the
//! transaction that made the reach. No specification governs the store:
//! our own design.

use ferrotask_engine::arm::{self, RecordTimers};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::execution::{self, ExecutionError};
use crate::executor::ExecutorError;
use crate::scope;
use crate::timer::{self, NewTimer};

/// The live scope `timer` of the record `record` is armed in: the
/// record's own, or for the event of an event choice group's branch, that
/// branch's scope inside the group's ("Timing and events", Arming).
pub(crate) async fn timer_scope(
    tx: &mut PgConnection,
    execution_id: Uuid,
    record: &RecordTimers,
    timer: &arm::Timer,
) -> Result<scope::ScopeId, ExecutorError> {
    let uid = execution::uuid(&record.record)?;
    if let arm::Slot::Branch(index) = timer.slot {
        let branch = record
            .branches
            .get(index)
            .ok_or(ExecutionError::Inconsistent)?;
        return Ok(scope::branch(tx, execution_id, uid, branch).await?);
    }
    Ok(scope::live_of(tx, execution_id, uid)
        .await?
        .ok_or(ExecutionError::Inconsistent)?
        .id)
}

/// Arms the timers of each record a reach created in that record's scope,
/// in the transaction that created it ("Timing and events", Arming).
pub(crate) async fn arm_timers(
    tx: &mut PgConnection,
    execution_id: Uuid,
    armed: &[RecordTimers],
) -> Result<(), ExecutorError> {
    for record in armed {
        for timer in &record.timers {
            let scope = timer_scope(tx, execution_id, record, timer).await?;
            timer::arm(
                tx,
                &NewTimer {
                    execution_id,
                    scope,
                    kind: &timer.slot.to_string(),
                    due_at: timer.due,
                    rule: None,
                    idempotency_key: &timer.key(&record.record),
                },
            )
            .await?;
        }
    }
    Ok(())
}
