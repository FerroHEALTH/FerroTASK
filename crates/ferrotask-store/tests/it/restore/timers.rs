// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The live timers of a restored store, recomputed from state, and the
//! execution they time.

use super::Roles;
use ferrotask_store::done::{self, Recovered};
use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::timer::{self, ClaimInstant};
use serde_json::json;
use uuid::Uuid;

/// The live timers of [`crate::executor::EXECUTION`]: kind, due instant and
/// the uid of the record whose scope holds them, by due instant.
pub(super) async fn live_timers(owner: &Store) -> Vec<(String, jiff::Timestamp, Uuid)> {
    let rows: Vec<(String, i64, Uuid)> = sqlx::query_as(
        "SELECT t.kind, (extract(epoch FROM t.due_at) * 1000000)::bigint, s.record_uid \
         FROM timer t JOIN scope s ON s.scope_id = t.scope_id \
         WHERE t.execution_id = $1 AND t.disarmed_at IS NULL AND t.fired_at IS NULL \
         ORDER BY t.due_at",
    )
    .bind(crate::executor::EXECUTION)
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

/// Activates [`crate::executor::EXECUTION`] at 12:00 for the subject of
/// `key`, with its definition stored as its artefact's canonical bytes:
/// `dose` waits 30 minutes, `review` times out after two hours and `check`
/// after one and is offered. Returns the three tasks' uids.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(super) async fn timed_execution(roles: &Roles, key: &SubjectKey) -> [Uuid; 3] {
    use crate::executor::timers::task_uuid;
    use crate::executor::{activate, create, group, task, work_plan};

    let timeout = |after: &str| {
        json!({
            "_type": "TIMEOUT_SPEC",
            "after": {"_type": "Iso8601_duration", "value": after},
            "outcome": "fail"
        })
    };
    let mut dose = task("dose");
    dose["start"] = json!({
        "_type": "START_SPEC",
        "events": [{"_type": "DURATION_EVENT", "duration": {"_type": "Iso8601_duration", "value": "PT30M"}}],
        "override": "prohibited",
        "confirmation": "none"
    });
    let mut review = task("review");
    review["timeout"] = timeout("PT2H");
    let mut check = task("check");
    check["timeout"] = timeout("PT1H");
    let plan = work_plan(&group("body", "parallel", &[dose, review, check]));
    crate::records::artefact(&roles.owner, &plan).await;
    crate::records::definition(&roles.application).await;
    create(&roles.application, &plan, key).await.unwrap();
    activate(&roles.application, &plan, key).await.unwrap();
    let mut uids = [Uuid::nil(); 3];
    for (uid, item) in uids.iter_mut().zip(["dose", "review", "check"]) {
        *uid = task_uuid(&roles.application, key, item, 1).await;
    }
    uids
}

/// Claims and fires every timer due at `at`, one transaction each, and
/// returns each fired timer's kind and due instant.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
pub(super) async fn fire(store: &Store, at: ClaimInstant) -> Vec<(String, jiff::Timestamp)> {
    let mut fired = Vec::new();
    for _ in 0..4 {
        let mut tx = store.pool().begin().await.unwrap();
        let Some(due) = timer::claim_due(&mut tx, "replica", at).await.unwrap() else {
            break;
        };
        let firing = serde_json::value::to_raw_value(&json!({"kind": due.kind})).unwrap();
        timer::mark_fired(&mut tx, &due, &firing).await.unwrap();
        tx.commit().await.unwrap();
        fired.push((due.kind, due.due_at));
    }
    fired
}

/// Records the task `item` of [`crate::executor::EXECUTION`] as done in
/// the lost window, as the CDR shows it.
pub(super) async fn done_in_lost_window(pool: &sqlx::PgPool, kek: &Kek, item: &str) {
    let recorded = done::record(
        pool,
        kek,
        &[Recovered {
            execution: crate::executor::EXECUTION,
            item_id: item.to_owned(),
            execution_number: 1,
            version: "8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1".to_owned(),
            entry_class: "OBSERVATION".to_owned(),
        }],
    )
    .await
    .unwrap();
    assert_eq!(1, recorded.len());
}
