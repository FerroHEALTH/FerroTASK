// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timers activation arms for each reached item, and an overdue one
//! fired once (PROC 2.0.0 draft, "Timing").

use ferrotask_store::execution;
use ferrotask_store::scope;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::timer::{self, NewTimer};
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use serde_json::json;
use uuid::Uuid;

use crate::support::{admitted, login_as, migrated};

use super::{EXECUTION, activate, create, group, task, work_plan};

/// The timers of [`EXECUTION`]: kind, due instant and the uid of the
/// record whose scope holds them, by due instant.
pub(super) async fn timers(owner: &Store) -> Vec<(String, jiff::Timestamp, Uuid)> {
    let rows: Vec<(String, i64, Uuid)> = sqlx::query_as(
        "SELECT t.kind, (extract(epoch FROM t.due_at) * 1000000)::bigint, s.record_uid \
         FROM timer t JOIN scope s ON s.scope_id = t.scope_id \
         WHERE t.execution_id = $1 ORDER BY t.due_at",
    )
    .bind(EXECUTION)
    .fetch_all(owner.pool())
    .await
    .unwrap();
    rows.into_iter()
        .map(|(kind, micros, record)| {
            (
                kind,
                jiff::Timestamp::from_microsecond(micros).unwrap(),
                record,
            )
        })
        .collect()
}

#[tokio::test]
async fn activation_arms_each_reached_items_timers_and_an_overdue_one_fires_once() {
    if !admitted("activation_arms_each_reached_items_timers_and_an_overdue_one_fires_once") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let mut dose = task("dose");
    dose["start"] = json!({
        "_type": "START_SPEC",
        "events": [{"_type": "DURATION_EVENT", "duration": {"_type": "Iso8601_duration", "value": "PT30M"}}],
        "override": "prohibited",
        "confirmation": "none"
    });
    let mut review = task("review");
    review["timeout"] = json!({
        "_type": "TIMEOUT_SPEC",
        "after": {"_type": "Iso8601_duration", "value": "PT2H"},
        "outcome": "fail"
    });
    let plan = work_plan(&group("body", "parallel", &[dose, review]));
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();

    let (dose, review) = (
        task_uuid(&store, &key, "dose", 1).await,
        task_uuid(&store, &key, "review", 1).await,
    );
    let half_past: jiff::Timestamp = "2027-01-04T12:30:00Z".parse().unwrap();
    let two: jiff::Timestamp = "2027-01-04T14:00:00Z".parse().unwrap();
    assert_eq!(
        vec![
            ("start/0".to_owned(), half_past, dose),
            ("timeout".to_owned(), two, review),
        ],
        timers(&owner).await,
        "each timer is armed in the scope of the task that holds it"
    );
    let mut conn = store.pool().acquire().await.unwrap();
    let due_time = execution::items(&mut conn, EXECUTION, Some(&key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) if task.item_id == "review" => task.due_time,
            _ => None,
        })
        .expect("the timeout sets the due time");
    assert_eq!(two, due_time.value.parse::<jiff::Timestamp>().unwrap());
    drop(conn);

    // A restart at 18:00 finds both timers overdue: each fires once, in due order.
    let restart = timer::ClaimInstant::At("2027-01-04T18:00:00Z".parse().unwrap());
    let mut fired = Vec::new();
    for _ in 0..3 {
        let mut tx = store.pool().begin().await.unwrap();
        let Some(due) = timer::claim_due(&mut tx, "replica", restart).await.unwrap() else {
            break;
        };
        let firing = serde_json::value::to_raw_value(&json!({"kind": due.kind})).unwrap();
        timer::mark_fired(&mut tx, &due, &firing).await.unwrap();
        tx.commit().await.unwrap();
        fired.push((due.kind, due.due_at));
    }
    assert_eq!(
        vec![
            ("start/0".to_owned(), half_past),
            ("timeout".to_owned(), two)
        ],
        fired
    );
}

/// The task execution of item `item` with number `number`.
pub(crate) async fn task_uuid(store: &Store, key: &SubjectKey, item: &str, number: i32) -> Uuid {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task)
                if task.item_id == item && task.execution_number == number =>
            {
                Some(execution::uuid(&task.uid).unwrap())
            }
            _ => None,
        })
        .unwrap()
}

/// Arms a timer in the work plan scope of [`EXECUTION`], which its
/// creation opened.
pub(crate) async fn armed_scope(store: &Store) {
    let mut tx = store.pool().begin().await.unwrap();
    let work_plan = scope::live_of(&mut tx, EXECUTION, EXECUTION)
        .await
        .unwrap()
        .expect("the work plan scope is open")
        .id;
    timer::arm(
        &mut tx,
        &NewTimer {
            execution_id: EXECUTION,
            scope: work_plan,
            kind: "timeout",
            due_at: "2027-01-05T12:00:00Z".parse().unwrap(),
            rule: None,
            idempotency_key: "timeout",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// The live scopes and the armed timers of [`EXECUTION`].
pub(crate) async fn armed(owner: &Store) -> (i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM scope WHERE execution_id = $1 AND left_at_seq IS NULL), \
                (SELECT count(*) FROM timer WHERE execution_id = $1 AND disarmed_at IS NULL)",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap()
}
