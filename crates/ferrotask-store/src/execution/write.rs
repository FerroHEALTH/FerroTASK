// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The rows a write stores beside its records: the work plan execution's
//! own, each task plan execution's with its scope, and each context value,
//! sealed or clear. No specification governs the store: our own design.

use super::codec::encode;
use super::expected::Expected;
use super::{ExecutionError, WORK_PLAN_COLUMN, Write, uuid};
use crate::seal::Column;

use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::scope::{self, NewScope, ScopeError, ScopeKind};
use crate::transition::Recording;

/// Whether a record in the status or state `name` has ended, so its scope
/// is left.
pub(super) fn ended(name: &str) -> bool {
    crate::erasure::ENDED.contains(&name)
}

/// A scope a write opens: the record's, inside its enclosing record's.
pub(super) struct Opening {
    pub(super) record: Uuid,
    pub(super) kind: ScopeKind,
    pub(super) enclosing: Uuid,
}

/// The scopes one write opens and the records whose scopes it leaves.
#[derive(Default)]
pub(super) struct Scoping {
    pub(super) opens: Vec<Opening>,
    pub(super) ends: Vec<Uuid>,
}

impl Scoping {
    /// Opens every new record's scope, each once its enclosing record's
    /// scope is open, then leaves the live scope of every record that
    /// ended, under the history sequence `seq`.
    pub(super) async fn apply(
        mut self,
        tx: &mut PgConnection,
        execution_id: Uuid,
        seq: i64,
    ) -> Result<(), ExecutionError> {
        while !self.opens.is_empty() {
            let mut waiting = Vec::new();
            let before = self.opens.len();
            for opening in std::mem::take(&mut self.opens) {
                match scope::live_of(tx, execution_id, opening.enclosing).await? {
                    Some(enclosing) => {
                        scope::open(
                            tx,
                            &NewScope {
                                execution_id,
                                kind: opening.kind,
                                record: opening.record,
                                branch: None,
                                enclosing: Some(enclosing.id),
                            },
                        )
                        .await?;
                    }
                    None => waiting.push(opening),
                }
            }
            if waiting.len() == before {
                return Err(ExecutionError::Scope(ScopeError::Left));
            }
            self.opens = waiting;
        }
        for record in self.ends {
            if let Some(live) = scope::live_of(tx, execution_id, record).await? {
                scope::leave(tx, live.id, live.row_version, seq).await?;
            }
        }
        Ok(())
    }
}

pub(super) async fn update_work_plan(
    tx: &mut PgConnection,
    execution_id: Uuid,
    record: &WorkPlanExecution,
    row_version: i64,
    recording: Recording<'_>,
    expected: &mut Expected,
) -> Result<(), ExecutionError> {
    let id = uuid(&record.uid)?;
    if id != execution_id {
        return Err(ExecutionError::Foreign);
    }
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM work_plan_execution WHERE execution_id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let status = status.ok_or(ExecutionError::Unknown)?;
    let individual = record.subject_kind == SubjectKind::Individual;
    let encoded = encode(
        record,
        individual,
        Column::row(WORK_PLAN_COLUMN, id),
        recording.subject,
    )?;
    let replaced_by = record.replaced_by.as_ref().map(uuid).transpose()?;
    let updated = sqlx::query(
        "UPDATE work_plan_execution SET status = $2, replaced_by = $3, record = $4::json, \
         record_sealed = $5, row_version = row_version + 1 \
         WHERE execution_id = $1 AND row_version = $6",
    )
    .bind(id)
    .bind(record.status.as_str())
    .bind(replaced_by)
    .bind(encoded.clear)
    .bind(encoded.sealed)
    .bind(row_version)
    .execute(&mut *tx)
    .await?;
    expected.changes(
        record,
        updated.rows_affected(),
        (id, status, record.status.as_str()),
    )
}

pub(super) async fn write_plan(
    tx: &mut PgConnection,
    execution_id: Uuid,
    plan: Write<'_, TaskPlanExecution>,
    expected: &mut Expected,
    scoping: &mut Scoping,
) -> Result<(), ExecutionError> {
    let (record, row_version) = match plan {
        Write::New(record) => (record, None),
        Write::Changed {
            record,
            row_version,
        } => (record, Some(row_version)),
    };
    if uuid(&record.work_plan_execution)? != execution_id {
        return Err(ExecutionError::Foreign);
    }
    let id = uuid(&record.uid)?;
    let json = serde_json::to_string(record)?;
    let Some(row_version) = row_version else {
        sqlx::query(
            "INSERT INTO task_plan_execution (plan_execution_id, execution_id, plan_id, \
             execution_number, started_by, status, record) \
             VALUES ($1, $2, $3, $4, $5, $6, $7::json)",
        )
        .bind(id)
        .bind(execution_id)
        .bind(&record.plan_id)
        .bind(record.execution_number)
        .bind(record.started_by.as_ref().map(uuid).transpose()?)
        .bind(record.status.as_str())
        .bind(json)
        .execute(&mut *tx)
        .await?;
        expected.stores(record, true)?;
        scoping.opens.push(Opening {
            record: id,
            kind: ScopeKind::TaskPlan,
            enclosing: execution_id,
        });
        if ended(record.status.as_str()) {
            scoping.ends.push(id);
        }
        return Ok(());
    };
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM task_plan_execution \
         WHERE plan_execution_id = $1 AND execution_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(execution_id)
    .fetch_optional(&mut *tx)
    .await?;
    let status = status.ok_or(ExecutionError::Unknown)?;
    let updated = sqlx::query(
        "UPDATE task_plan_execution SET status = $2, record = $3::json, \
         row_version = row_version + 1 WHERE plan_execution_id = $1 AND row_version = $4",
    )
    .bind(id)
    .bind(record.status.as_str())
    .bind(json)
    .bind(row_version)
    .execute(&mut *tx)
    .await?;
    expected.changes(
        record,
        updated.rows_affected(),
        (id, status, record.status.as_str()),
    )
}

/// The sealed column of a context value's record.
pub(super) const VALUE_COLUMN: &str = "context_value.record_sealed";

/// The UUID a present context value names when the value is a
/// `HIER_OBJECT_ID` whose value is a UUID, such as the `uid` of an
/// `EVALUATION_RESULT` a `result_variable` receives.
///
/// The store keeps it in the clear beside the value, so the retention purge
/// keeps a result while a running execution holds its `uid` (CDS 3.0.0
/// draft, "The evaluation service").
pub(super) fn named_uid(value: &ContextValue) -> Option<Uuid> {
    let json = value.value.as_deref()?;
    if json.get("_type")?.as_str()? != "HIER_OBJECT_ID" {
        return None;
    }
    // NOTE: CDS 3.0.0 draft, "The evaluation service": a result uid is a UUID, so any other value names no result.
    let id = <HierObjectId as serde::Deserialize>::deserialize(json).ok()?;
    Uuid::try_parse(id.value()).ok()
}

pub(super) async fn write_value(
    tx: &mut PgConnection,
    execution_id: Uuid,
    value: &ContextValue,
    recording: Recording<'_>,
    expected: &mut Expected,
) -> Result<(), ExecutionError> {
    if uuid(&value.work_plan_execution)? != execution_id {
        return Err(ExecutionError::Foreign);
    }
    let subject_kind: Option<String> =
        sqlx::query_scalar("SELECT subject_kind FROM work_plan_execution WHERE execution_id = $1")
            .bind(execution_id)
            .fetch_optional(&mut *tx)
            .await?;
    let individual = subject_kind.ok_or(ExecutionError::Unknown)? == "individual";
    let scope = value.scope.as_ref().map(uuid).transpose()?;
    let id = scope.unwrap_or(execution_id);
    let encoded = encode(
        value,
        individual,
        Column::named(VALUE_COLUMN, &value.variable, id),
        recording.subject,
    )?;
    sqlx::query(
        "INSERT INTO context_value (execution_id, variable, scope, value_state, key_id, record, \
         record_sealed, seal_algorithm, names_uid) VALUES ($1, $2, $3, $4, $5, $6::json, $7, $8, $9) \
         ON CONFLICT (execution_id, variable, scope) DO UPDATE SET value_state = EXCLUDED.value_state, \
         key_id = EXCLUDED.key_id, record = EXCLUDED.record, record_sealed = EXCLUDED.record_sealed, \
         seal_algorithm = EXCLUDED.seal_algorithm, names_uid = EXCLUDED.names_uid, \
         row_version = context_value.row_version + 1",
    )
    .bind(execution_id)
    .bind(&value.variable)
    .bind(scope)
    .bind(value.state.as_str())
    .bind(encoded.key_id)
    .bind(encoded.clear)
    .bind(encoded.sealed)
    .bind(encoded.seal_algorithm)
    .bind(named_uid(value))
    .execute(&mut *tx)
    .await?;
    expected.stores(value, true)?;
    Ok(())
}
