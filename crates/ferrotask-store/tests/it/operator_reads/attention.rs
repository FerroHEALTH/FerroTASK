// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executions that need attention, the execution counts, and the end
//! a store keeps or refuses.

use ferrotask_operator_api::sort::{ExecutionKey, Key as _};
use ferrotask_store::execution::listing;
use ferrotask_store::store::Store;

use crate::support::{admitted, login_as, migrated, run};

use super::{PLAN, upload};

/// The executions the attention cases count, invented for them: each id
/// with its status and subject kind, created a minute apart in this order.
const ATTENDED: [(&str, &str, &str); 8] = [
    ("00000000-0000-4000-8000-0000000a7e01", "active", "group"),
    ("00000000-0000-4000-8000-0000000a7e02", "active", "group"),
    ("00000000-0000-4000-8000-0000000a7e03", "active", "group"),
    ("00000000-0000-4000-8000-0000000a7e04", "suspended", "group"),
    ("00000000-0000-4000-8000-0000000a7e05", "completed", "group"),
    ("00000000-0000-4000-8000-0000000a7e06", "completed", "group"),
    ("00000000-0000-4000-8000-0000000a7e07", "active", "group"),
    (
        "00000000-0000-4000-8000-0000000a7e08",
        "active",
        "individual",
    ),
];

/// Writes [`ATTENDED`] with what each needs or does not need attention
/// for: a failed item (1), a failed item a retry answers (2), a pending
/// proposal (3), an overdue timer (4), a held commit point of an ended
/// execution (5), a pending proposal of an ended execution (6), nothing (7)
/// and a failed item under a subject key an erasure destroyed (8).
async fn attended(owner: &Store) {
    upload(owner, &PLAN, "tp", "org.example::plan").await;
    for (minute, (execution, status, kind)) in ATTENDED.iter().enumerate() {
        let (record, sealed) = if *kind == "individual" {
            (
                "NULL",
                "decode(repeat('ab', 29), 'hex'), '00000000-0000-4000-8000-00000000dead', 'aes-256-gcm'",
            )
        } else {
            ("'{}'::json", "NULL, NULL, NULL")
        };
        run(
            owner,
            format!(
                "{deploy}INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, record, \
                 record_sealed, key_id, seal_algorithm, created_at, {deployed_columns}) \
                 VALUES ('{execution}', decode('{}', 'hex'), '{kind}', '{status}', {record}, {sealed}, \
                 timestamptz '2026-12-01T09:00:00Z' + interval '{minute} minutes', {deployed_values})",
                hex::encode(PLAN),
                deploy = crate::records::DEPLOY,
                deployed_columns = crate::records::DEPLOYED_COLUMNS,
                deployed_values = crate::records::DEPLOYED_VALUES,
            ),
        )
        .await
        .unwrap();
    }
    let [e1, e2, e3, e4, e5, e6, _, e8] = ATTENDED.map(|(execution, _, _)| execution);
    for (n, execution) in [(1, e1), (2, e2), (8, e8)] {
        run(
            owner,
            format!(
                "INSERT INTO task_plan_execution (plan_execution_id, execution_id, plan_id, execution_number, status, record) \
                 VALUES ('00000000-0000-4000-8000-0000000b7e0{n}', '{execution}', 'p1', 1, 'active', '{{}}'::json); \
                 INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, is_group, item_id, execution_number, state, record) \
                 VALUES ('00000000-0000-4000-8000-0000000c7e0{n}', '{execution}', '00000000-0000-4000-8000-0000000b7e0{n}', false, 't1', 1, 'failed', '{{}}'::json)"
            ),
        )
        .await
        .unwrap();
    }
    run(
        owner,
        format!(
            "INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, is_group, item_id, execution_number, state, record, retry_of) \
             VALUES ('00000000-0000-4000-8000-0000000d7e02', '{e2}', '00000000-0000-4000-8000-0000000b7e02', false, 't1', 2, 'underway', '{{}}'::json, \
             '00000000-0000-4000-8000-0000000c7e02'); \
             INSERT INTO proposal (proposal_id, execution_id, target, move, proposal_state, record) \
             VALUES ('proposal-3', '{e3}', 't1', 'start', 'pending', '{{}}'::jsonb), \
             ('proposal-6', '{e6}', 't1', 'start', 'pending', '{{}}'::jsonb); \
             INSERT INTO scope (scope_id, execution_id, kind, record_uid) \
             VALUES ('00000000-0000-4000-8000-0000000e7e04', '{e4}', 'work_plan', '{e4}'); \
             INSERT INTO timer (timer_id, execution_id, scope_id, kind, due_at, idempotency_key) \
             VALUES ('00000000-0000-4000-8000-0000000f7e04', '{e4}', '00000000-0000-4000-8000-0000000e7e04', 'due', \
             clock_timestamp() - interval '1 hour', 'attention-4'); \
             INSERT INTO commit_point (commit_id, execution_id, artefact_hash, commit_key, template_id, key_id, \
             ehr_id_sealed, composition_sealed, commit_state, seal_algorithm) \
             VALUES ('00000000-0000-4000-8000-000000107e05', '{e5}', decode('{}', 'hex'), 'commit-5', 'org.example.note.v1', \
             '00000000-0000-4000-8000-00000000beef', decode(repeat('ab', 29), 'hex'), decode(repeat('ab', 29), 'hex'), 'held', 'aes-256-gcm')",
            hex::encode(PLAN)
        ),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn the_executions_that_need_attention_are_listed_by_creation() {
    if !admitted("the_executions_that_need_attention_are_listed_by_creation") {
        return;
    }
    let (postgres, owner) = migrated().await;
    attended(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut conn = application.pool().acquire().await.unwrap();
    let rows = listing::listed(
        &mut conn,
        listing::Selection {
            statuses: None,
            attention: true,
        },
        ExecutionKey::DEFAULT,
        None,
        10,
    )
    .await
    .unwrap();
    let [e1, _, e3, e4, e5, _, _, e8] = ATTENDED.map(|(execution, _, _)| execution);
    assert_eq!(
        vec![e1, e3, e4, e5, e8],
        rows.iter()
            .map(|row| row.place.execution_id.to_string())
            .collect::<Vec<_>>(),
        "a failed item, a pending proposal, an overdue timer and a held point need attention; \
         a retried item, an ended execution's proposal and an idle execution do not \
         (the erased subject's execution is left out by the API, which holds no key for it)"
    );
    let active: Vec<String> = vec![String::from("active")];
    let only_active = listing::listed(
        &mut conn,
        listing::Selection {
            statuses: Some(&active),
            attention: true,
        },
        ExecutionKey::DEFAULT,
        None,
        10,
    )
    .await
    .unwrap();
    assert_eq!(
        vec![e1, e3, e8],
        only_active
            .iter()
            .map(|row| row.place.execution_id.to_string())
            .collect::<Vec<_>>(),
        "the status filter narrows the attention filter"
    );
}

#[tokio::test]
async fn the_execution_counts_name_active_attention_and_ended_and_leave_out_an_erased_subject() {
    if !admitted(
        "the_execution_counts_name_active_attention_and_ended_and_leave_out_an_erased_subject",
    ) {
        return;
    }
    let (postgres, owner) = migrated().await;
    attended(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut conn = application.pool().acquire().await.unwrap();
    let today = listing::counted(&mut conn, None).await.unwrap();
    assert_eq!(
        (4, 4, 2),
        (today.active, today.attention, today.ended),
        "{today:?}"
    );
    assert!(
        today.ended_since.ends_with("T00:00:00.000000Z"),
        "{today:?}"
    );
    assert!(today.measured_at.ends_with('Z'), "{today:?}");
    let later: jiff::Timestamp = "2999-01-01T00:00:00Z".parse().unwrap();
    let none_since = listing::counted(&mut conn, Some(later.as_microsecond()))
        .await
        .unwrap();
    assert_eq!(
        0, none_since.ended,
        "nothing ended after an instant to come"
    );
    assert_eq!(4, none_since.active);
    let ended: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT (SELECT ended_at::text FROM work_plan_execution WHERE execution_id = $1), \
         (SELECT ended_at::text FROM work_plan_execution WHERE execution_id = $2)",
    )
    .bind(uuid::Uuid::parse_str(ATTENDED[0].0).unwrap())
    .bind(uuid::Uuid::parse_str(ATTENDED[4].0).unwrap())
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert!(ended.0.is_none(), "an active execution has no end");
    assert!(ended.1.is_some(), "a completed execution records its end");
}

#[tokio::test]
async fn an_end_is_kept_and_a_recorded_end_without_a_terminal_status_is_refused() {
    if !admitted("an_end_is_kept_and_a_recorded_end_without_a_terminal_status_is_refused") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    attended(&owner).await;
    let e5 = ATTENDED[4].0;
    let first: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT ended_at::text FROM work_plan_execution WHERE execution_id = '{e5}'"
    )))
    .fetch_one(owner.pool())
    .await
    .unwrap();
    run(
        &owner,
        format!(
            "UPDATE work_plan_execution SET status = 'entered_in_error' WHERE execution_id = '{e5}'"
        ),
    )
    .await
    .unwrap();
    let kept: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT ended_at::text FROM work_plan_execution WHERE execution_id = '{e5}'"
    )))
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        first, kept,
        "a terminal status moving to another keeps its end"
    );
    let e1 = ATTENDED[0].0;
    run(
        &owner,
        format!("ALTER TABLE work_plan_execution DISABLE TRIGGER work_plan_execution_records_end; \
                 UPDATE work_plan_execution SET ended_at = clock_timestamp() WHERE execution_id = '{e1}'"),
    )
    .await
    .unwrap_err();
}
