// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The listing of the work plan executions (`docs/architecture.md`
//! section 12).
//!
//! It reads one slice at a time in the order a sort names, each continuing
//! after the place the last ended at, over an index that holds that order.

use ferrotask_operator_api::execution::{ExecutionCounts, STATUSES};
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

/// Which work plan executions a listing or a count selects.
#[derive(Debug, Clone, Copy, Default)]
pub struct Selection<'a> {
    /// The statuses selected, every status when `None`.
    pub statuses: Option<&'a [String]>,
    /// Only the executions that need attention ([`NEEDS_ATTENTION`]).
    pub attention: bool,
}

/// The condition an execution `w` needs attention under.
///
/// By the database clock: a commit point of it `held` or in
/// `commit pending`, or, while it has not ended, an overdue timer as the
/// scheduler counts one, a `failed` item no retry answers, an open dispatch
/// whose callback was refused, or a `pending` proposal.
// NOTE: no specification governs which records need an operator's attention: our own design.
pub const NEEDS_ATTENTION: &str = "(EXISTS (SELECT 1 FROM commit_point c \
     WHERE c.execution_id = w.execution_id AND c.commit_state IN ('held', 'commit pending')) \
     OR (w.ended_at IS NULL AND (\
       EXISTS (SELECT 1 FROM timer t WHERE t.execution_id = w.execution_id \
         AND t.fired_at IS NULL AND t.claimed_at IS NULL AND t.disarmed_at IS NULL \
         AND t.due_at <= clock_timestamp()) \
       OR EXISTS (SELECT 1 FROM item_execution i WHERE i.execution_id = w.execution_id \
         AND i.state = 'failed' AND NOT EXISTS \
           (SELECT 1 FROM item_execution r WHERE r.retry_of = i.item_execution_id)) \
       OR EXISTS (SELECT 1 FROM dispatch d WHERE d.execution_id = w.execution_id \
         AND d.dispatch_state = 'open' AND d.callback_refused_at IS NOT NULL) \
       OR EXISTS (SELECT 1 FROM proposal p WHERE p.execution_id = w.execution_id \
         AND p.proposal_state = 'pending'))))";

/// Names at most `limit` work plan executions after `after`, each with its
/// row.
///
/// The executions are those `selection` selects, in the order `sort`
/// names, read in one statement over the index of that order.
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
    selection: Selection<'_>,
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
            "($6::text, timestamptz 'epoch' + $2 * interval '1 microsecond', $3::uuid)",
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
           AND (NOT $5::boolean OR {NEEDS_ATTENTION}) \
           AND ($2::bigint IS NULL OR ({keys}) {beyond} {place}) \
         ORDER BY {order} LIMIT $4",
        beyond = page::beyond(sort.direction),
    );
    let mut query = sqlx::query_as(sqlx::AssertSqlSafe(statement))
        .bind(selection.statuses)
        .bind(after.map(|place| place.created_at_micros))
        .bind(after.map(|place| place.execution_id))
        .bind(limit)
        .bind(selection.attention);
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

/// Counts the executions in `active`, needing attention and ended, and the
/// open and unclaimed tasks of the active ones.
///
/// An execution needs attention under [`NEEDS_ATTENTION`], and the ended
/// ones are those ended at or after `ended_since` microseconds since the
/// Unix epoch, or since the start of the current UTC day when `None`, all
/// at one instant by the database clock. A task is open in `available`,
/// `underway` or `suspended`, and unclaimed in `available` with no owner
/// (PROC 2.0.0 draft, "Task lifecycle": claiming is allocation, not a state).
///
/// An execution or task whose subject key an erasure destroyed is not
/// counted, as a listing leaves it out. The reading names no execution.
///
/// # Errors
///
/// Returns [`ExecutionError::Store`] when the read fails.
pub async fn counted(
    conn: &mut PgConnection,
    ended_since: Option<i64>,
) -> Result<ExecutionCounts, ExecutionError> {
    let statement = format!(
        "WITH now AS (SELECT clock_timestamp() AS at), \
         since AS (SELECT coalesce(timestamptz 'epoch' + $1::bigint * interval '1 microsecond', \
           date_trunc('day', (SELECT at FROM now) AT TIME ZONE 'UTC') AT TIME ZONE 'UTC') AS at), \
         kept AS (SELECT w.* FROM work_plan_execution w WHERE w.key_id IS NULL \
           OR EXISTS (SELECT 1 FROM subject_key k WHERE k.key_id = w.key_id)), \
         open AS (SELECT i.state, i.owner_index FROM item_execution i \
           JOIN kept w ON w.execution_id = i.execution_id AND w.status = 'active' \
           WHERE NOT i.is_group AND i.state IN ('available', 'underway', 'suspended') \
             AND (i.key_id IS NULL \
               OR EXISTS (SELECT 1 FROM subject_key k WHERE k.key_id = i.key_id))) \
         SELECT {at}, \
           (SELECT count(*) FROM kept w WHERE w.status = 'active'), \
           (SELECT count(*) FROM kept w WHERE {NEEDS_ATTENTION}), \
           (SELECT count(*) FROM kept w WHERE w.ended_at >= (SELECT at FROM since)), \
           {since}, \
           (SELECT count(*) FROM open), \
           (SELECT count(*) FROM open WHERE state = 'available' AND owner_index IS NULL)",
        at = instant("(SELECT at FROM now)"),
        since = instant("(SELECT at FROM since)"),
    );
    let (measured_at, active, attention, ended, ended_since, open_tasks, unclaimed_tasks): (
        String,
        i64,
        i64,
        i64,
        String,
        i64,
        i64,
    ) = sqlx::query_as(sqlx::AssertSqlSafe(statement))
        .bind(ended_since)
        .fetch_one(&mut *conn)
        .await?;
    Ok(ExecutionCounts {
        measured_at,
        active,
        attention,
        ended,
        ended_since,
        open_tasks,
        unclaimed_tasks,
    })
}

/// The SQL that renders the instant `column` as RFC 3339 text in UTC with
/// microseconds.
pub(super) fn instant(column: &str) -> String {
    format!("to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')")
}
