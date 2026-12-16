// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The listing of the work plan executions (`docs/architecture.md`
//! section 12).
//!
//! It reads one slice at a time in the order a sort names, each continuing
//! after the place the last ended at, over an index that holds that order.

use ferrotask_operator_api::execution::STATUSES;
use ferrotask_operator_api::sort::{ExecutionKey, Sort};
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{ExecutionError, Stored, WorkPlanRow, work_plan_from_row};
use crate::page;
use crate::seal::SubjectKey;

/// Where a listing continues: after the execution `execution_id` in
/// `status`, created at `created_at_micros` microseconds since the Unix
/// epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListPlace {
    /// The execution's `EXECUTION_STATUS` value.
    pub status: &'static str,
    /// When the execution was created.
    pub created_at_micros: i64,
    /// The execution.
    pub execution_id: Uuid,
}

/// One work plan execution of a listing slice, its record not yet opened.
#[derive(Debug)]
pub struct Listed {
    /// Where the listing continues after this execution.
    pub place: ListPlace,
    /// The subject key its record is sealed under; `None` for a group
    /// subject's.
    pub key_id: Option<Uuid>,
    row: WorkPlanRow,
}

impl Listed {
    /// Opens the record with `key`, the subject key it is sealed under.
    ///
    /// # Errors
    ///
    /// As [`super::work_plan`] for a record that does not open or disagrees
    /// with its columns.
    pub fn open(
        self,
        key: Option<&SubjectKey>,
    ) -> Result<Stored<WorkPlanExecution>, ExecutionError> {
        work_plan_from_row(self.place.execution_id, self.row, key)
    }
}

/// A listing row: the place, the key id and the work plan row.
type ListedRow = (
    Uuid,
    i64,
    String,
    Option<String>,
    Option<Vec<u8>>,
    Option<Uuid>,
    Option<String>,
    i64,
    Option<Uuid>,
);

/// Names at most `limit` work plan executions after `after`, each with its
/// row.
///
/// The executions are those whose status is one of `statuses`, or of any
/// status when `statuses` is `None`, in the order `sort` names, read in one
/// statement over the index of that order.
///
/// `created` walks `work_plan_execution_listing` and `status` walks
/// `work_plan_execution_by_status`, each with the creation time and the
/// execution id after the key, so the order is total.
///
/// # Errors
///
/// Returns [`ExecutionError::Inconsistent`] for a row whose status is no
/// `EXECUTION_STATUS` value and [`ExecutionError::Store`] when the read
/// fails.
pub async fn listed(
    conn: &mut PgConnection,
    statuses: Option<&[String]>,
    sort: Sort<ExecutionKey>,
    after: Option<ListPlace>,
    limit: usize,
) -> Result<Vec<Listed>, ExecutionError> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let (keys, place) = match sort.key {
        ExecutionKey::Created => (
            "w.created_at, w.execution_id",
            "(timestamptz 'epoch' + $2 * interval '1 microsecond', $3::uuid)",
        ),
        ExecutionKey::Status => (
            "w.status, w.created_at, w.execution_id",
            "($5::text, timestamptz 'epoch' + $2 * interval '1 microsecond', $3::uuid)",
        ),
    };
    let order = match sort.key {
        ExecutionKey::Created => "w.created_at {0}, w.execution_id {0}",
        ExecutionKey::Status => "w.status {0}, w.created_at {0}, w.execution_id {0}",
    }
    .replace("{0}", page::keyword(sort.direction));
    let statement = format!(
        "SELECT w.execution_id, (extract(epoch FROM w.created_at) * 1000000)::bigint, \
         w.status, w.record::text, w.record_sealed, w.key_id, w.seal_algorithm, w.row_version, \
         (SELECT h.segment_id FROM history_segment h WHERE h.instance_id = w.execution_id \
          ORDER BY h.first_seq DESC LIMIT 1) \
         FROM work_plan_execution w \
         WHERE ($1::text[] IS NULL OR w.status = ANY($1)) \
           AND ($2::bigint IS NULL OR ({keys}) {beyond} {place}) \
         ORDER BY {order} LIMIT $4",
        beyond = page::beyond(sort.direction),
    );
    let mut query = sqlx::query_as(sqlx::AssertSqlSafe(statement))
        .bind(statuses)
        .bind(after.map(|place| place.created_at_micros))
        .bind(after.map(|place| place.execution_id))
        .bind(limit);
    if sort.key == ExecutionKey::Status {
        query = query.bind(after.map(|place| place.status));
    }
    let rows: Vec<ListedRow> = query.fetch_all(&mut *conn).await?;
    rows.into_iter()
        .map(
            |(
                execution_id,
                created_at_micros,
                status,
                clear,
                sealed,
                key_id,
                seal,
                version,
                head,
            )| {
                let known = STATUSES
                    .iter()
                    .find(|known| **known == status)
                    .copied()
                    .ok_or(ExecutionError::Inconsistent)?;
                Ok(Listed {
                    place: ListPlace {
                        status: known,
                        created_at_micros,
                        execution_id,
                    },
                    key_id,
                    row: (status, clear, sealed, key_id, seal, version, head),
                })
            },
        )
        .collect()
}
