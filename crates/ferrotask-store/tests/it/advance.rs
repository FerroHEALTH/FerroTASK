// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The engine's own moves after a reach or an end, through the store: a
//! reached task with no start condition is enabled in the write that
//! reaches it, a task's end reaches the next member of a sequential group
//! and moves its enclosing groups, the task plan follows its body, and the
//! work plan execution terminates with its last plan, each in the
//! transaction of the move that causes it (PROC 2.0.0 draft, "Phases",
//! "Availability", "Aggregate state"). Each case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.

use std::collections::BTreeMap;

use ferrotask_store::execution;
use ferrotask_store::history;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use serde_json::json;

use crate::executor::performing::perform;
use crate::executor::{EXECUTION, activate, create, group, read_plan, task, work_plan};
use crate::support::{admitted, login_as, migrated};

/// Each item execution's state, by item id and execution number.
async fn states(store: &Store, key: &SubjectKey) -> BTreeMap<String, String> {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) => (task.item_id, task.state.as_str().to_owned()),
            ItemExecution::GroupExecution(group) => {
                (group.item_id, group.state.as_str().to_owned())
            }
        })
        .collect()
}

fn state(states: &BTreeMap<String, String>, item: &str) -> Option<String> {
    states.get(item).cloned()
}

/// The status of the one task plan execution of [`EXECUTION`].
async fn plan_status(store: &Store) -> ExecutionStatus {
    let mut conn = store.pool().acquire().await.unwrap();
    let plans = execution::plans(&mut conn, EXECUTION).await.unwrap();
    plans[0].record.status.clone()
}

/// A task whose `start` waits for a precondition that is false: the
/// execution's `target_volume` is 500.
#[expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]
fn gated(id: &str) -> serde_json::Value {
    let mut item = task(id);
    item["start"] = json!({
        "_type": "START_SPEC",
        "override": "prohibited",
        "confirmation": "none",
        "preconditions": [{
            "_type": "CONTEXT_EXPRESSION",
            "expression": "target_volume > 1000",
            "type": "Boolean"
        }]
    });
    item
}

/// A migrated store's application role, the subject's key, and
/// [`EXECUTION`] of `plan` created and activated.
async fn activated(plan: &WorkPlan) -> (Store, SubjectKey, impl Sized) {
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    create(&store, plan, &key).await.unwrap();
    activate(&store, plan, &key).await.unwrap();
    (store, key, (postgres, owner))
}

/// Moves task `item` by `verb` at its current row version, a nurse's
/// `transition`, and returns the history head it reported.
async fn moved(store: &Store, key: &SubjectKey, plan: &WorkPlan, item: &str, verb: &str) -> i64 {
    let uid = crate::executor::timers::task_uuid(store, key, item, 1).await;
    let read = ferrotask_store::executor::task::read_task(store.pool(), uid, Some(key))
        .await
        .unwrap();
    perform(store, key, plan, item, verb, read.row_version, Vec::new())
        .await
        .unwrap()
        .head
        .seq
}

/// The sequence of the last history event of [`EXECUTION`].
async fn last_seq(store: &Store) -> i64 {
    history::rows(store.pool(), EXECUTION)
        .await
        .unwrap()
        .last()
        .unwrap()
        .seq
}

#[tokio::test]
async fn a_reached_task_with_no_start_is_enabled_in_the_write_that_reaches_it() {
    if !admitted("a_reached_task_with_no_start_is_enabled_in_the_write_that_reaches_it") {
        return;
    }
    let plan = work_plan(&group("body", "parallel", &[task("a"), gated("b")]));
    let (store, key, _containers) = activated(&plan).await;
    let states = states(&store, &key).await;
    assert_eq!(Some("available".to_owned()), state(&states, "a"));
    assert_eq!(
        Some("planned".to_owned()),
        state(&states, "b"),
        "a task with a start waits for it"
    );
    assert_eq!(
        Some("available".to_owned()),
        state(&states, "body"),
        "the group is offered while a member is and none has started"
    );
    assert_eq!(ExecutionStatus::Active, plan_status(&store).await);
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
async fn a_task_s_end_reaches_the_next_member_and_moves_its_groups_in_the_move_s_transaction() {
    if !admitted(
        "a_task_s_end_reaches_the_next_member_and_moves_its_groups_in_the_move_s_transaction",
    ) {
        return;
    }
    let inner = group("inner", "parallel", &[task("a"), task("b")]);
    let plan = work_plan(&group("body", "sequential", &[inner, task("c")]));
    let (store, key, _containers) = activated(&plan).await;
    let states_now = states(&store, &key).await;
    assert_eq!(Some("available".to_owned()), state(&states_now, "a"));
    assert_eq!(Some("available".to_owned()), state(&states_now, "b"));
    assert_eq!(
        None,
        state(&states_now, "c"),
        "a sequential group reaches its next member only when the previous ends"
    );

    let head = moved(&store, &key, &plan, "a", "commence").await;
    assert_eq!(
        last_seq(&store).await,
        head,
        "the move reports its last event"
    );
    let states_now = states(&store, &key).await;
    assert_eq!(Some("underway".to_owned()), state(&states_now, "inner"));
    assert_eq!(Some("underway".to_owned()), state(&states_now, "body"));

    moved(&store, &key, &plan, "a", "finish").await;
    assert_eq!(None, state(&states(&store, &key).await, "c"));
    moved(&store, &key, &plan, "b", "commence").await;
    let head = moved(&store, &key, &plan, "b", "finish").await;
    assert_eq!(
        last_seq(&store).await,
        head,
        "the group's end and the next member commit with the move"
    );
    let states_now = states(&store, &key).await;
    assert_eq!(Some("completed".to_owned()), state(&states_now, "inner"));
    assert_eq!(
        Some("available".to_owned()),
        state(&states_now, "c"),
        "the next member is reached and enabled"
    );
    assert_eq!(Some("underway".to_owned()), state(&states_now, "body"));
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
async fn the_plan_follows_its_body_and_the_execution_terminates_with_its_last_plan() {
    if !admitted("the_plan_follows_its_body_and_the_execution_terminates_with_its_last_plan") {
        return;
    }
    let plan = work_plan(&group("body", "sequential", &[task("a"), task("b")]));
    let (store, key, _containers) = activated(&plan).await;
    moved(&store, &key, &plan, "a", "commence").await;
    moved(&store, &key, &plan, "a", "finish").await;
    assert_eq!(ExecutionStatus::Active, plan_status(&store).await);
    assert_eq!(
        ExecutionStatus::Active,
        read_plan(&store, &key).await.record.status
    );
    moved(&store, &key, &plan, "b", "commence").await;
    let head = moved(&store, &key, &plan, "b", "finish").await;
    assert_eq!(
        last_seq(&store).await,
        head,
        "the end commits with the move"
    );
    assert_eq!(
        Some("completed".to_owned()),
        state(&states(&store, &key).await, "body")
    );
    assert_eq!(ExecutionStatus::Completed, plan_status(&store).await);
    let execution = read_plan(&store, &key).await.record;
    assert_eq!(ExecutionStatus::Completed, execution.status);
    assert!(execution.termination_time.is_some());
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
async fn a_required_member_s_failure_ends_the_plan_and_the_execution_failed() {
    if !admitted("a_required_member_s_failure_ends_the_plan_and_the_execution_failed") {
        return;
    }
    let plan = work_plan(&group("body", "sequential", &[task("a"), task("b")]));
    let (store, key, _containers) = activated(&plan).await;
    moved(&store, &key, &plan, "a", "commence").await;
    moved(&store, &key, &plan, "a", "fail").await;
    let states_now = states(&store, &key).await;
    assert_eq!(Some("failed".to_owned()), state(&states_now, "body"));
    assert_eq!(
        None,
        state(&states_now, "b"),
        "a failed group reaches no more"
    );
    assert_eq!(ExecutionStatus::Failed, plan_status(&store).await);
    assert_eq!(
        ExecutionStatus::Failed,
        read_plan(&store, &key).await.record.status
    );
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn the_next_member_reached_after_a_move_arms_its_timeout() {
    if !admitted("the_next_member_reached_after_a_move_arms_its_timeout") {
        return;
    }
    let mut b = task("b");
    b["timeout"] = json!({
        "_type": "TIMEOUT_SPEC",
        "after": {"_type": "Iso8601_duration", "value": "PT1H"},
        "outcome": "abandon"
    });
    let plan = work_plan(&group("body", "sequential", &[task("a"), b]));
    let (store, key, _containers) = activated(&plan).await;
    moved(&store, &key, &plan, "a", "commence").await;
    moved(&store, &key, &plan, "a", "finish").await;
    let uid = crate::executor::timers::task_uuid(&store, &key, "b", 1).await;
    let reached = ferrotask_store::executor::task::read_task(store.pool(), uid, Some(&key))
        .await
        .unwrap()
        .task;
    let due: jiff::Timestamp = "2027-01-04T13:00:00Z".parse().unwrap();
    assert_eq!(
        Some(due),
        reached
            .due_time
            .as_deref()
            .map(|at| at.value.parse::<jiff::Timestamp>().unwrap()),
        "the timeout gives the reached member its due time"
    );
    let armed: Vec<(String, i64)> = sqlx::query_as(
        "SELECT kind, (extract(epoch FROM due_at) * 1000000)::bigint FROM timer \
         WHERE execution_id = $1 AND fired_at IS NULL AND disarmed_at IS NULL ORDER BY due_at",
    )
    .bind(EXECUTION)
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(
        vec![("timeout".to_owned(), due.as_microsecond())],
        armed,
        "the member's timeout is armed when the member is reached"
    );
    history::verify(store.pool(), EXECUTION).await.unwrap();
}
