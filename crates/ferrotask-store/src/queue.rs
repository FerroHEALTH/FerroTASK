// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The depths of the store's work queues and the scheduler's state, which
//! the operator console shows (`docs/architecture.md` sections 12, 25.4,
//! 25.8 and 25.10).
//!
//! One statement counts each queue by the database clock, the clock the
//! scheduler fires timers by, so every figure of a reading is of one
//! instant. A reading counts rows and names none: no execution, commit
//! point, EHR or CDR answer. No specification governs this: our own design.

use ferrotask_operator_api::governance::{
    CommitQueue, DeliveryQueue, DispatchQueue, JournalQueue, QueueReport, SchedulerState,
};
use sqlx::PgPool;

/// An instant as RFC 3339 text in UTC with microseconds.
macro_rules! instant {
    ($column:literal) => {
        concat!(
            "to_char(",
            $column,
            " AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')"
        )
    };
}

/// The statement that reads every depth at one instant.
const DEPTHS: &str = concat!(
    "WITH now AS (SELECT clock_timestamp() AS at), \
     live AS (SELECT due_at, claimed_at, fired_at FROM timer WHERE disarmed_at IS NULL) \
     SELECT ",
    instant!("(SELECT at FROM now)"),
    ", \
     (SELECT count(*) FROM commit_point WHERE commit_state = 'intent'), \
     (SELECT count(*) FROM commit_point WHERE commit_state = 'commit pending'), \
     (SELECT count(*) FROM commit_point WHERE commit_state = 'held'), \
     (SELECT ",
    instant!("min(next_attempt_at)"),
    " FROM commit_point WHERE commit_state IN ('intent', 'commit pending')), \
     (SELECT count(*) FROM dispatch_due WHERE held_version IS NULL), \
     (SELECT count(*) FROM dispatch_due WHERE held_version IS NOT NULL), \
     (SELECT count(*) FROM dispatch WHERE dispatch_state = 'open'), \
     (SELECT count(*) FROM dispatch WHERE cancel_state = 'owed'), \
     (SELECT count(*) FROM event_delivery WHERE attempts > 0), \
     (SELECT count(*) FROM journal_outbox WHERE published_at IS NULL AND superseded_by IS NULL), \
     (SELECT count(*) FROM live WHERE claimed_at IS NULL AND due_at > (SELECT at FROM now)), \
     (SELECT count(*) FROM live WHERE claimed_at IS NULL AND due_at <= (SELECT at FROM now)), \
     (SELECT ",
    instant!("min(due_at)"),
    " FROM live WHERE claimed_at IS NULL AND due_at <= (SELECT at FROM now)), \
     (SELECT count(*) FROM live WHERE claimed_at IS NOT NULL AND fired_at IS NULL)"
);

/// Reads the depth of every work queue and the scheduler's state.
///
/// # Errors
///
/// Returns the store's error when the read fails.
pub async fn depths(pool: &PgPool) -> Result<QueueReport, sqlx::Error> {
    type Row = (
        String,
        i64,
        i64,
        i64,
        Option<String>,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        Option<String>,
        i64,
    );
    let (
        measured_at,
        intent,
        commit_pending,
        held,
        next_attempt,
        due,
        dispatch_held,
        open,
        cancellations_owed,
        failing,
        unpublished,
        armed,
        overdue,
        oldest_overdue,
        firing,
    ): Row = sqlx::query_as(DEPTHS).fetch_one(pool).await?;
    Ok(QueueReport {
        measured_at,
        commit_points: CommitQueue {
            intent,
            commit_pending,
            held,
            next_attempt,
        },
        dispatch: DispatchQueue {
            due,
            held: dispatch_held,
            open,
            cancellations_owed,
        },
        deliveries: DeliveryQueue { failing },
        journal: JournalQueue { unpublished },
        scheduler: SchedulerState {
            armed,
            overdue,
            oldest_overdue,
            firing,
        },
    })
}
