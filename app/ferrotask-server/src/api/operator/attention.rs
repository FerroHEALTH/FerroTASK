// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What each listed execution needs attention for, its task named from the
//! work plan the execution runs (`docs/architecture.md` section 12).
//!
//! The store reads the condition from the columns it keeps in the clear;
//! the name is the plan item's `name` in the definition, never a value of
//! the patient's record. No specification governs this: our own design.

use std::collections::BTreeMap;

use ferrotask_engine::phase;
use ferrotask_engine::worklist::item_name;
use ferrotask_operator_api::execution::{Attention, AttentionTask};
use ferrotask_store::execution::{ExecutionError, attention};
use ferrotask_store::library;
use openehr_rm::prelude::DvText;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::api::error::ApiError;

/// Reads what each of `executions` needs attention for, keyed by execution;
/// an execution that needs none has no entry.
///
/// # Errors
///
/// [`crate::api::error::proc::UNAVAILABLE`] when the store fails, a work
/// plan does not read, or a noted item is not in its work plan.
pub async fn read(
    conn: &mut PgConnection,
    executions: &[Uuid],
) -> Result<BTreeMap<Uuid, Attention>, ApiError> {
    let noted = attention::noted(conn, executions)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let mut read = BTreeMap::new();
    for (execution, noted) in noted {
        let task = match noted.item_id {
            Some(item_id) => {
                let (_, plan) = library::work_plan_of(conn, execution)
                    .await
                    .map_err(|error| ApiError::store(&error))?
                    .ok_or_else(|| ApiError::store(&ExecutionError::Inconsistent))?;
                let item = phase::plan_item(&plan, &item_id)
                    .ok_or_else(|| ApiError::store(&ExecutionError::Inconsistent))?;
                let name = match item_name(item) {
                    DvText::DvText(text) => text.value.clone(),
                    DvText::DvCodedText(text) => text.value.clone(),
                };
                Some(AttentionTask {
                    name,
                    item_id,
                    due_time: noted.due_time,
                })
            }
            None => None,
        };
        read.insert(
            execution,
            Attention {
                condition: noted.condition,
                since: noted.since,
                refusal: noted.refusal,
                task,
            },
        );
    }
    Ok(read)
}
