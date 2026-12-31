// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executions that need attention, the execution counts, and the end
//! a store keeps or refuses.

use ferrotask_operator_api::sort::{ExecutionKey, Key as _};
use ferrotask_store::execution::{attention, listing};
use ferrotask_store::store::Store;

use crate::support::{admitted, login_as, migrated, run};

use super::{PLAN, erase, subject_keys, upload};

/// One execution's attention as a case reads it: the execution, the
/// condition, since when, the item and its due instant.
type Read<'a> = (
    String,
    &'a str,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
);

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
    subject_keys(owner).await;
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
    erase(owner).await;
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

#[tokio::test]
async fn the_open_tasks_are_those_of_active_executions_and_the_unclaimed_have_no_owner() {
    if !admitted("the_open_tasks_are_those_of_active_executions_and_the_unclaimed_have_no_owner") {
        return;
    }
    let (postgres, owner) = migrated().await;
    attended(&owner).await;
    let [_, _, _, e4, _, _, e7, _] = ATTENDED.map(|(execution, _, _)| execution);
    run(
        &owner,
        format!(
            "INSERT INTO task_plan_execution (plan_execution_id, execution_id, plan_id, execution_number, status, record) \
             VALUES ('00000000-0000-4000-8000-0000000b7e07', '{e7}', 'p1', 1, 'active', '{{}}'::json), \
             ('00000000-0000-4000-8000-0000000b7e04', '{e4}', 'p1', 1, 'active', '{{}}'::json); \
             INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, is_group, item_id, execution_number, state, record, \
             owner_index, index_algorithm) \
             VALUES ('00000000-0000-4000-8000-000000117e07', '{e7}', '00000000-0000-4000-8000-0000000b7e07', false, 't1', 1, 'available', '{{}}'::json, NULL, NULL), \
             ('00000000-0000-4000-8000-000000127e07', '{e7}', '00000000-0000-4000-8000-0000000b7e07', false, 't2', 1, 'available', '{{}}'::json, \
             decode(repeat('cd', 32), 'hex'), 'sha-256'), \
             ('00000000-0000-4000-8000-000000137e07', '{e7}', '00000000-0000-4000-8000-0000000b7e07', false, 't3', 1, 'completed', '{{}}'::json, NULL, NULL), \
             ('00000000-0000-4000-8000-000000147e07', '{e7}', '00000000-0000-4000-8000-0000000b7e07', true, 'g1', 1, 'underway', '{{}}'::json, NULL, NULL), \
             ('00000000-0000-4000-8000-000000117e04', '{e4}', '00000000-0000-4000-8000-0000000b7e04', false, 't1', 1, 'available', '{{}}'::json, NULL, NULL)"
        ),
    )
    .await
    .unwrap();
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut conn = application.pool().acquire().await.unwrap();
    let counts = listing::counted(&mut conn, None).await.unwrap();
    assert_eq!(
        (3, 1),
        (counts.open_tasks, counts.unclaimed_tasks),
        "the retry underway and the two available tasks of active executions are open, the one \
         with no owner unclaimed; a completed task, a group and a task of a suspended execution \
         are not: {counts:?}"
    );
}

#[tokio::test]
async fn each_execution_that_needs_attention_names_its_first_condition_and_task() {
    if !admitted("each_execution_that_needs_attention_names_its_first_condition_and_task") {
        return;
    }
    let (postgres, owner) = migrated().await;
    attended(&owner).await;
    let [e1, _, _, _, _, _, _, _] = ATTENDED.map(|(execution, _, _)| execution);
    run(
        &owner,
        format!(
            "UPDATE item_execution SET due_second = 1764579600, due_nanosecond = 0 \
             WHERE item_execution_id = '00000000-0000-4000-8000-0000000c7e08'; \
             INSERT INTO commit_point (commit_id, execution_id, artefact_hash, commit_key, template_id, key_id, \
             ehr_id_sealed, composition_sealed, commit_state, seal_algorithm, created_at) \
             VALUES ('00000000-0000-4000-8000-000000157e01', '{e1}', decode('{}', 'hex'), 'commit-1', 'org.example.note.v1', \
             '00000000-0000-4000-8000-00000000beef', decode(repeat('ab', 29), 'hex'), decode(repeat('ab', 29), 'hex'), \
             'commit pending', 'aes-256-gcm', timestamptz '2026-12-01T10:00:00Z')",
            hex::encode(PLAN)
        ),
    )
    .await
    .unwrap();
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let mut conn = application.pool().acquire().await.unwrap();
    let ids: Vec<uuid::Uuid> = ATTENDED
        .iter()
        .map(|(execution, _, _)| uuid::Uuid::parse_str(execution).unwrap())
        .collect();
    let noted = ferrotask_store::execution::attention::noted(&mut conn, &ids)
        .await
        .unwrap();
    let read: Vec<Read<'_>> = noted
        .iter()
        .map(|(execution, noted)| {
            (
                execution.to_string(),
                noted.condition.as_str(),
                noted.since.as_deref(),
                noted.item_id.as_deref(),
                noted.due_time.as_deref(),
            )
        })
        .collect();
    let [e1, _, e3, e4, e5, _, _, e8] = ATTENDED.map(|(execution, _, _)| execution);
    assert_eq!(read.len(), 5, "{read:?}");
    assert_eq!(
        (
            e1.to_owned(),
            "commit_pending",
            Some("2026-12-01T10:00:00.000000Z"),
            None,
            None
        ),
        read[0],
        "a commit pending comes before the failed task of the same execution"
    );
    assert_eq!(
        (e3.to_owned(), "proposal_pending", None, None, None),
        read[1]
    );
    assert_eq!(e4, read[2].0);
    assert_eq!("timer_overdue", read[2].1, "{read:?}");
    assert!(
        read[2].2.is_some(),
        "an overdue timer names its due instant"
    );
    assert_eq!(
        None, read[2].3,
        "a timer of the work plan's scope names no task"
    );
    assert_eq!(
        (e5.to_owned(), "commit_held", read[3].2, None, None),
        read[3],
        "a held point of an ended execution still needs attention"
    );
    assert!(
        read[3].2.is_some(),
        "a held point names since when it waits"
    );
    assert_eq!(
        (
            e8.to_owned(),
            "task_failed",
            None,
            Some("t1"),
            Some("2025-12-01T09:00:00Z")
        ),
        read[4],
        "a failed task names its item and its due instant"
    );
    let alone = ferrotask_store::execution::attention::noted(
        &mut conn,
        &[uuid::Uuid::parse_str(ATTENDED[0].0).unwrap()],
    )
    .await
    .unwrap();
    assert_eq!(1, alone.len(), "only the executions asked for are read");
}

// NOTE: no specification governs the condition: our own design (docs/architecture.md section 12).
#[tokio::test]
async fn an_open_dispatch_whose_callback_was_refused_needs_attention_until_it_closes() {
    if !admitted("an_open_dispatch_whose_callback_was_refused_needs_attention_until_it_closes") {
        return;
    }
    let (postgres, owner) = migrated().await;
    attended(&owner).await;
    let [_, _, _, _, _, _, e7, _] = ATTENDED.map(|(execution, _, _)| execution);
    run(
        &owner,
        format!(
            "INSERT INTO task_plan_execution (plan_execution_id, execution_id, plan_id, execution_number, status, record) \
             VALUES ('00000000-0000-4000-8000-0000000b7e07', '{e7}', 'p1', 1, 'active', '{{}}'::json); \
             INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, is_group, item_id, execution_number, state, record) \
             VALUES ('00000000-0000-4000-8000-0000000c7e07', '{e7}', '00000000-0000-4000-8000-0000000b7e07', false, 't1', 1, 'underway', '{{}}'::json); \
             INSERT INTO dispatch (correlation_id, execution_id, task_execution_id, service, operation, dispatch_state) \
             VALUES ('00000000-0000-4000-8000-0000000d7e07', '{e7}', '00000000-0000-4000-8000-0000000c7e07', 'lab', 'order', 'open')"
        ),
    )
    .await
    .unwrap();
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let pool = application.pool();
    let mut conn = pool.acquire().await.unwrap();
    let execution = uuid::Uuid::parse_str(e7).unwrap();
    let correlation = uuid::Uuid::parse_str("00000000-0000-4000-8000-0000000d7e07").unwrap();
    let quiet = attention::noted(&mut conn, &[execution]).await.unwrap();
    assert!(quiet.is_empty(), "a dispatch that waits needs nobody");
    ferrotask_store::dispatch::callback_refused(pool, correlation, "P-COMMIT")
        .await
        .unwrap();
    let noted = attention::noted(&mut conn, &[execution]).await.unwrap();
    let noted = noted.get(&execution).expect("the execution is noted");
    assert_eq!("callback_refused", noted.condition.as_str());
    assert_eq!(Some("P-COMMIT"), noted.refusal.as_deref());
    assert_eq!(Some("t1"), noted.item_id.as_deref());
    assert!(noted.since.is_some(), "since the refusal");
    let before = listing::counted(&mut conn, None).await.unwrap().attention;
    run(
        &owner,
        "UPDATE dispatch SET dispatch_state = 'closed', closed_at = clock_timestamp()".to_owned(),
    )
    .await
    .unwrap();
    let closed = attention::noted(&mut conn, &[execution]).await.unwrap();
    assert!(closed.is_empty(), "the task waits no more");
    assert_eq!(
        before - 1,
        listing::counted(&mut conn, None).await.unwrap().attention
    );
}
