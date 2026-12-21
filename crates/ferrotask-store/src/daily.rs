// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The counts of each of the last days (`docs/architecture.md` section 12).
//!
//! The operator console's Overview charts them: the executions created,
//! the commit points committed and the cards issued and accepted.
//!
//! One statement reads every day by the database clock, each a calendar
//! day in the time zone it is given. A committed commit point is never
//! written again, so its `updated_at` is when it committed. The counts name
//! no execution, commit point or card. No specification governs this: our
//! own design.

use ferrotask_operator_api::governance::{DailyCounts, DayCount};
use sqlx::PgPool;

/// The statement that reads the last `$2` days in the time zone `$1`.
const DAYS: &str = "WITH now AS (SELECT clock_timestamp() AS at), \
     days AS (SELECT ((SELECT at FROM now) AT TIME ZONE $1)::date - n AS day \
       FROM generate_series(0, $2 - 1) AS n), \
     bounds AS (SELECT (min(day)::timestamp AT TIME ZONE $1) AS from_at FROM days), \
     started AS (SELECT (w.created_at AT TIME ZONE $1)::date AS day, count(*) AS n \
       FROM work_plan_execution w WHERE w.created_at >= (SELECT from_at FROM bounds) \
         AND (w.key_id IS NULL \
           OR EXISTS (SELECT 1 FROM subject_key k WHERE k.key_id = w.key_id)) \
       GROUP BY 1), \
     committed AS (SELECT (c.updated_at AT TIME ZONE $1)::date AS day, count(*) AS n \
       FROM commit_point c WHERE c.commit_state = 'committed' \
         AND c.updated_at >= (SELECT from_at FROM bounds) \
       GROUP BY 1), \
     cards AS (SELECT (h.issued_at AT TIME ZONE $1)::date AS day, count(*) AS n, \
         count(*) FILTER (WHERE EXISTS (SELECT 1 FROM hook_feedback f \
           WHERE f.card_uuid = h.card_uuid AND f.outcome = 'accepted')) AS accepted \
       FROM hook_card h WHERE h.issued_at >= (SELECT from_at FROM bounds) \
       GROUP BY 1) \
     SELECT to_char((SELECT at FROM now) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
       to_char(d.day, 'YYYY-MM-DD'), coalesce(s.n, 0), coalesce(c.n, 0), \
       coalesce(k.n, 0), coalesce(k.accepted, 0) \
     FROM days d LEFT JOIN started s USING (day) LEFT JOIN committed c USING (day) \
       LEFT JOIN cards k USING (day) \
     ORDER BY d.day";

/// Reads the counts of the last `days` days, today included, in the IANA
/// time zone `time_zone`.
///
/// # Errors
///
/// Returns the store's error when the read fails, a time zone the
/// database does not know included, and [`sqlx::Error::RowNotFound`] for
/// `days` 0, which reads no day.
pub async fn counted(
    pool: &PgPool,
    time_zone: &str,
    days: u16,
) -> Result<DailyCounts, sqlx::Error> {
    let rows: Vec<(String, String, i64, i64, i64, i64)> = sqlx::query_as(DAYS)
        .bind(time_zone)
        .bind(i32::from(days))
        .fetch_all(pool)
        .await?;
    let measured_at = rows
        .first()
        .map(|(measured_at, ..)| measured_at.clone())
        .ok_or(sqlx::Error::RowNotFound)?;
    Ok(DailyCounts {
        measured_at,
        time_zone: time_zone.to_owned(),
        days: rows
            .into_iter()
            .map(|(_, day, started, committed, cards, accepted)| DayCount {
                day,
                started,
                committed,
                cards,
                accepted,
            })
            .collect(),
    })
}
