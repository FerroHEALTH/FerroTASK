// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The migrations apply once under the advisory lock, and create the tables
//! and roles of the store.

use ferrotask_store::store::{MIGRATOR, ROLES, Store, migrate};
use ferrotask_testkit::containers::postgres;

use crate::support::{admitted, owner};

/// The tables of docs/architecture.md section 8.1.
const TABLES: [&str; 66] = [
    "_sqlx_migrations",
    "action_offer",
    "appointment",
    "approval",
    "artefact",
    "artefact_dependency",
    "artefact_lifecycle",
    "artefact_template",
    "automation_grant",
    "cds_jti",
    "change_set",
    "change_set_member",
    "commit_point",
    "compiled_program",
    "contest",
    "contest_outcome",
    "context_value",
    "deployment",
    "dispatch",
    "dispatch_due",
    "erase_event_pending",
    "erased_member",
    "erasure_candidate",
    "erasure_replay_missing",
    "erasure_request",
    "event_delivery",
    "event_subscription",
    "event_subscription_subject",
    "feed_position",
    "halt",
    "head_checkpoint",
    "history",
    "history_anchor",
    "history_segment",
    "hold",
    "hook_card",
    "hook_feedback",
    "hook_suggestion",
    "item_execution",
    "journal_head",
    "journal_outbox",
    "journal_refused",
    "lookup_key",
    "lost_instance",
    "occurrence",
    "poll_position",
    "proposal",
    "reevaluation",
    "restore_epoch",
    "safe_mode",
    "scope",
    "setting",
    "sink_reading",
    "subject_key",
    "subject_key_link",
    "subscription",
    "suspension",
    "task_plan_execution",
    "template",
    "timer",
    "timer_rearm",
    "unattended_act",
    "user_mapping",
    "watch",
    "watch_reread",
    "work_plan_execution",
    "worklist_item",
];

#[tokio::test]
async fn two_replicas_migrating_at_once_apply_each_migration_once() {
    if !admitted("two_replicas_migrating_at_once_apply_each_migration_once") {
        return;
    }
    let postgres = postgres().await.unwrap();
    let (one, other) = (owner(&postgres), owner(&postgres));
    let (first, second) = tokio::join!(migrate(&one), migrate(&other));
    first.unwrap();
    second.unwrap();
    let store = Store::connect(&owner(&postgres), 1).await.unwrap();
    let applied: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations WHERE success")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(
        i64::try_from(MIGRATOR.iter().count()).unwrap(),
        applied,
        "each migration is applied once"
    );
    // A later start finds nothing to apply.
    migrate(&owner(&postgres)).await.unwrap();
    let mut tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' ORDER BY tablename",
    )
    .fetch_all(store.pool())
    .await
    .unwrap();
    tables.sort();
    let mut expected: Vec<String> = TABLES.iter().map(|table| (*table).to_owned()).collect();
    expected.sort();
    assert_eq!(expected, tables, "the tables of section 8.1 exist");
    for role in ROLES {
        let login: bool = sqlx::query_scalar("SELECT rolcanlogin FROM pg_roles WHERE rolname = $1")
            .bind(role)
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert!(!login, "{role} is a group role without a login");
    }
}
