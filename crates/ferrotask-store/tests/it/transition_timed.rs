// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timed gate of a task transition (`docs/architecture.md` section 16,
//! #97): in the perf lane alone, the p99 of a transition at 64 tasks held
//! under 50 ms; the statements of a transition are #811's count gate
//! (`statements.rs`). The case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

use ferrotask_engine::execution::Act;
use ferrotask_store::executor;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::timed::{p99, timed_enabled};
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use uuid::Uuid;

use crate::executor::{EXECUTION, activate, at, create, group, nurse, recording, task, work_plan};
use crate::support::{admitted, login_as, migrated};

/// Moves the task `item`, read at `expected`, by a nurse's `verb`.
async fn moved(
    store: &Store,
    plan: &WorkPlan,
    key: &SubjectKey,
    item: Uuid,
    expected: i64,
    verb: &TaskTransition,
) {
    let (caller, at) = (nurse(), at());
    executor::transition(
        store.pool(),
        &FixtureCdr::default(),
        executor::Transitioning {
            task: item,
            expected,
            verb,
            definition: plan,
            task_definitions: &[],
            entries: Vec::new(),
            rights: ferrotask_engine::perform::Rights::default(),
            comment: None,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        recording(key),
    )
    .await
    .unwrap();
}

// NOTE: docs/architecture.md section 16 (#97): the p99 of a transition at 64 tasks stays under 50 ms on the perf lane's idle runner.
#[tokio::test]
async fn a_transition_at_64_tasks_stays_within_50_ms_at_p99() {
    if !admitted("a_transition_at_64_tasks_stays_within_50_ms_at_p99") || !timed_enabled() {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let members: Vec<_> = (0..64).map(|n| task(&format!("t{n}"))).collect();
    let plan = work_plan(&group("body", "parallel", &members));
    let key = crate::support::subject_key();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let mut took = Vec::with_capacity(128);
    for (verb, from) in [
        (TaskTransition::Commence, "available"),
        (TaskTransition::Finish, "underway"),
    ] {
        let tasks: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT item_execution_id, row_version FROM item_execution \
             WHERE execution_id = $1 AND NOT is_group AND state = $2 ORDER BY item_execution_id",
        )
        .bind(EXECUTION)
        .bind(from)
        .fetch_all(owner.pool())
        .await
        .unwrap();
        for (item, _) in tasks {
            let expected: i64 = sqlx::query_scalar(
                "SELECT row_version FROM item_execution WHERE item_execution_id = $1",
            )
            .bind(item)
            .fetch_one(owner.pool())
            .await
            .unwrap();
            let started = std::time::Instant::now();
            moved(&store, &plan, &key, item, expected, &verb).await;
            took.push(started.elapsed());
        }
    }
    let p99 = p99(&took).unwrap();
    assert!(
        p99 < std::time::Duration::from_millis(50),
        "p99 {p99:?} at 64 tasks over the 50 ms budget"
    );
}
