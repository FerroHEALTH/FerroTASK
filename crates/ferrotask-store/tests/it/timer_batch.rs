// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timers of one claimed batch on one execution read its state once
//! (#890): the seven timeouts a batch of eight adds to a batch of one run
//! no state read, counted by `pg_stat_statements` for the application's
//! role. No specification governs it: our own design. Each
//! case says it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use std::sync::Arc;

use serde_json::Value;

use crate::executor::{group, task, work_plan};
use crate::support::{admitted, run};
use crate::timing::{activated, fire, states, timeout};

/// The most statements a batch of eight timeouts on one execution may run
/// beyond what a batch of one runs: 168 measured, 196 while each timer read
/// the execution's state again.
const EIGHT_OVER_ONE: i64 = 168;

/// Fires the timeouts of `size` parallel tasks, each due at 13:00, in one
/// batch, and returns the statements the application's role ran for it.
async fn batch(size: usize) -> i64 {
    let tasks: Vec<Value> = (0..size)
        .map(|n| {
            let mut timed = task(&format!("t{n}"));
            timed["timeout"] = timeout("PT1H", "fail");
            timed
        })
        .collect();
    let plan = work_plan(&group("body", "parallel", &tasks));
    let (owner, application, key, _postgres) = activated(&plan).await;
    run(&owner, "CREATE EXTENSION pg_stat_statements")
        .await
        .unwrap();
    run(&owner, "SELECT pg_stat_statements_reset()")
        .await
        .unwrap();
    let key = Arc::new(key);
    let fired = fire(&application, &key, "replica", "2027-01-04T13:00:00Z").await;
    let counted: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(s.calls), 0)::bigint FROM pg_stat_statements s \
         JOIN pg_roles r ON r.oid = s.userid WHERE r.rolname = 'ferrotask_application_login' \
         AND s.query NOT LIKE '%pg_catalog.%' AND s.query NOT LIKE '%pg_stat_statements%'",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(size, fired.len(), "{fired:?}");
    assert_eq!(
        vec!["failed"],
        states(&application, &key, "t0").await,
        "a fired timeout fails the task nobody started"
    );
    counted
}

#[tokio::test]
async fn the_timers_of_one_batch_read_their_execution_once() {
    if !admitted("the_timers_of_one_batch_read_their_execution_once") {
        return;
    }
    let one = batch(1).await;
    let eight = batch(8).await;
    eprintln!("statements of a batch of one timeout: {one}; of eight: {eight}");
    assert!(
        eight - one <= EIGHT_OVER_ONE,
        "eight timeouts ran {eight} statements against {one} for one"
    );
}
