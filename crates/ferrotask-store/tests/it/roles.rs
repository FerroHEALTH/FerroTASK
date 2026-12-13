// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Each of the four roles holds its grants and nothing else, and the
//! row-level policies hold the retention role to anchored, oldest-first
//! segments.

use ferrotask_store::store::Store;

use crate::support::{
    admitted, approve_retention, constraint, login_as, migrated, run, signed, sqlstate,
};

/// The SQLSTATE PostgreSQL answers a missing privilege or a row-level
/// policy's refused insert with.
const INSUFFICIENT_PRIVILEGE: &str = "42501";

const INSTANCE: &str = "00000000-0000-4000-8000-000000000001";

/// Appends `count` rows to the chain of [`INSTANCE`], each recorded four
/// years ago when `expired`, past the three-year default, as `store`.
async fn append(store: &Store, from: i64, count: i64, expired: bool) {
    for seq in from..from + count {
        let age = if expired { "4 years" } else { "0 days" };
        let prev = if seq == 1 {
            "NULL".to_owned()
        } else {
            format!("decode(repeat('{:02x}', 32), 'hex')", seq - 1)
        };
        let statement = format!(
            "INSERT INTO history (instance_id, seq, event_kind, recorded_at, artefact_kind, data_category, body, prev_hash, chain_hash, hash_algorithm) \
             VALUES ('{INSTANCE}', {seq}, 'transition', clock_timestamp() - interval '{age}', \
             'tp', 'default', '\\x00', {prev}, decode(repeat('{seq:02x}', 32), 'hex'), 'sha-256')"
        );
        run(store, statement).await.unwrap();
    }
}

/// Signs an anchor over `first..=last` of [`INSTANCE`] as `store`.
async fn anchor(store: &Store, first: i64, last: i64) -> Result<(), sqlx::Error> {
    let key_id = signed().key_id();
    let signature = signed().signature();
    let statement = format!(
        "INSERT INTO history_anchor (instance_id, first_seq, last_seq, head_hash, key_id, signature, \
         signature_algorithm, hash_algorithm) \
         VALUES ('{INSTANCE}', {first}, {last}, decode(repeat('{last:02x}', 32), 'hex'), {key_id}, \
         {signature}, 'openpgp-v6-id30', 'sha-256')"
    );
    run(store, statement).await.map(|_| ())
}

async fn rows(store: &Store) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM history")
        .fetch_one(store.pool())
        .await
        .unwrap()
}

async fn refused(store: &Store, statement: &str) {
    let error = run(store, statement.to_owned()).await.unwrap_err();
    assert_eq!(
        INSUFFICIENT_PRIVILEGE,
        sqlstate(&error),
        "{statement} is refused"
    );
}

#[tokio::test]
async fn the_application_role_cannot_change_or_delete_the_history() {
    if !admitted("the_application_role_cannot_change_or_delete_the_history") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    append(&application, 1, 2, true).await;
    refused(&application, "UPDATE history SET event_kind = 'x'").await;
    refused(&application, "DELETE FROM history").await;
    refused(&application, "DELETE FROM subject_key").await;
    refused(&application, "UPDATE subject_key SET kek_id = 'x'").await;
    run(
        &application,
        "SELECT * FROM history_anchor, head_checkpoint, restore_epoch",
    )
    .await
    .unwrap();
    refused(
        &application,
        &format!(
            "INSERT INTO head_checkpoint (leaf_count, leaves, merkle_root, key_id, signature, \
             signature_algorithm, hash_algorithm) \
             VALUES (0, '[]', decode(repeat('00', 32), 'hex'), {}, {}, 'openpgp-v6-id30', 'sha-256')",
            signed().key_id(),
            signed().signature()
        ),
    )
    .await;
    refused(&application, "SELECT * FROM erasure_request").await;
    assert_eq!(2, rows(&application).await, "the history is whole");
    // Not even the owner changes a history row.
    let error = run(&owner, "UPDATE history SET event_kind = 'x'")
        .await
        .unwrap_err();
    assert_eq!(INSUFFICIENT_PRIVILEGE, sqlstate(&error));
}

#[tokio::test]
async fn the_retention_role_deletes_only_an_anchored_expired_oldest_segment() {
    if !admitted("the_retention_role_deletes_only_an_anchored_expired_oldest_segment") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    let retention = login_as(&postgres, &owner, "ferrotask_retention").await;
    approve_retention(&owner, r#"{"default_days":1095}"#).await;
    append(&application, 1, 4, true).await;
    append(&application, 5, 2, false).await;

    // Without an anchor the purge reaches no row.
    run(&retention, "DELETE FROM history").await.unwrap();
    assert_eq!(6, rows(&owner).await, "nothing goes without an anchor");

    // The signer anchors only a segment the purge may delete.
    let error = anchor(&signer, 2, 3).await.unwrap_err();
    assert_eq!(
        INSUFFICIENT_PRIVILEGE,
        sqlstate(&error),
        "a segment not at the oldest row"
    );
    let error = anchor(&signer, 1, 5).await.unwrap_err();
    assert_eq!(
        INSUFFICIENT_PRIVILEGE,
        sqlstate(&error),
        "a segment with a row still kept"
    );
    refused(
        &retention,
        &format!(
            "INSERT INTO history_anchor (instance_id, first_seq, last_seq, head_hash, key_id, signature, \
             signature_algorithm, hash_algorithm) VALUES ('00000000-0000-4000-8000-000000000001', 1, 2, \
             decode(repeat('01', 32), 'hex'), {}, {}, 'openpgp-v6-id30', 'sha-256')",
            signed().key_id(),
            signed().signature()
        ),
    )
    .await;
    anchor(&signer, 1, 3).await.unwrap();

    run(&retention, "DELETE FROM history").await.unwrap();
    let left: Vec<i64> = sqlx::query_scalar("SELECT seq FROM history ORDER BY seq")
        .fetch_all(owner.pool())
        .await
        .unwrap();
    assert_eq!(vec![4, 5, 6], left, "exactly the anchored segment went");

    // The signer and the retention role write nothing else.
    refused(&signer, "DELETE FROM history").await;
    refused(&signer, "INSERT INTO history (instance_id, seq, event_kind, artefact_kind, data_category, body, chain_hash, hash_algorithm) VALUES ('00000000-0000-4000-8000-000000000002', 1, 'x', 'tp', 'default', '\\x00', decode(repeat('00', 32), 'hex'), 'sha-256')").await;
    refused(&signer, "SELECT * FROM subject_key").await;
    refused(&retention, "INSERT INTO history (instance_id, seq, event_kind, artefact_kind, data_category, body, chain_hash, hash_algorithm) VALUES ('00000000-0000-4000-8000-000000000002', 1, 'x', 'tp', 'default', '\\x00', decode(repeat('00', 32), 'hex'), 'sha-256')").await;
    refused(&retention, "DELETE FROM history_anchor").await;
}

/// Two subjects, each with a key, an instance and its runtime rows.
const SUBJECTS: [(&str, &str, &str); 2] = [
    (
        "00000000-0000-4000-8000-0000000000aa",
        "11",
        "00000000-0000-4000-8000-0000000000a1",
    ),
    (
        "00000000-0000-4000-8000-0000000000bb",
        "22",
        "00000000-0000-4000-8000-0000000000b1",
    ),
];

async fn two_subjects(application: &Store) {
    run(
        application,
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'tp', 'plan', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
    )
    .await
    .unwrap();
    for (key, index, instance) in SUBJECTS {
        run(
            application,
            format!(
                "INSERT INTO subject_key (key_id, ehr_index, wrapped_key, kek_id, lookup_key_id, ehr_id_sealed, \
                 ehr_index_algorithm, wrap_algorithm, seal_algorithm) \
                 VALUES ('{key}', decode(repeat('{index}', 32), 'hex'), '\\x01', 'kek-1', 'lookup-1', decode(repeat('dd', 40), 'hex'), \
                 'hmac-sha-256', 'aes-256-gcm', 'aes-256-gcm'); \
                 INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, key_id, record_sealed, seal_algorithm) \
                 VALUES ('{instance}', decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'individual', 'active', '{key}', decode(repeat('cc', 40), 'hex'), 'aes-256-gcm'); \
                 INSERT INTO task_plan_execution (plan_execution_id, execution_id, plan_id, execution_number, status, record) \
                 VALUES ('{instance}', '{instance}', 'p1', 1, 'active', '{{}}'); \
                 INSERT INTO item_execution (item_execution_id, execution_id, plan_execution_id, is_group, item_id, execution_number, state, record) \
                 VALUES ('{instance}', '{instance}', '{instance}', false, 't1', 1, 'available', '{{}}'); \
                 INSERT INTO scope (scope_id, execution_id, kind, record_uid) \
                 VALUES (gen_random_uuid(), '{instance}', 'work_plan', '{instance}'); \
                 INSERT INTO timer (timer_id, execution_id, scope_id, kind, due_at, idempotency_key) \
                 SELECT gen_random_uuid(), '{instance}', scope_id, 'wait', now(), '{instance}-t1' \
                 FROM scope WHERE execution_id = '{instance}'; \
                 INSERT INTO worklist_priority (execution_id, task_execution_id, priority, artefact_hash, decision_record, grant_id, template_hashes) \
                 VALUES ('{instance}', '{instance}', 'urgent', decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'd1', 1, ARRAY[]::bytea[])"
            ),
        )
        .await
        .unwrap();
    }
}

async fn count(store: &Store, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn the_privacy_role_erases_one_subject_and_keeps_the_history() {
    if !admitted("the_privacy_role_erases_one_subject_and_keeps_the_history") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    two_subjects(&application).await;
    append(&application, 1, 1, false).await;
    run(
        &application,
        format!(
            "INSERT INTO erasure_request (key_id, origin, journal_entry) \
             VALUES ('{}', 'cdr_erase_event', decode(repeat('ee', 32), 'hex'))",
            SUBJECTS[0].0
        ),
    )
    .await
    .unwrap();

    // Without the subject named, the privacy role's deletes reach nothing.
    run(&privacy, "DELETE FROM item_execution").await.unwrap();
    assert_eq!(
        2,
        count(&owner, "item_execution").await,
        "no subject, no delete"
    );

    let (key, _, instance) = SUBJECTS[0];
    run(
        &privacy,
        format!(
            "BEGIN; \
             SET LOCAL ferrotask.erasing_key = '{key}'; \
             UPDATE work_plan_execution SET status = 'abandoned' WHERE key_id = '{key}'; \
             DELETE FROM item_execution; DELETE FROM task_plan_execution; DELETE FROM timer; \
             DELETE FROM commit_point; DELETE FROM subscription; DELETE FROM worklist_item; \
             DELETE FROM worklist_priority; DELETE FROM scope; DELETE FROM subject_key WHERE key_id = '{key}'; \
             DELETE FROM erasure_request WHERE key_id = '{key}'; \
             COMMIT"
        ),
    )
    .await
    .unwrap();
    for table in [
        "task_plan_execution",
        "item_execution",
        "scope",
        "timer",
        "worklist_priority",
        "subject_key",
    ] {
        assert_eq!(
            1,
            count(&owner, table).await,
            "only the erased subject's {table} rows went"
        );
    }
    let state: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT status FROM work_plan_execution WHERE execution_id = '{instance}'"
    )))
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!("abandoned", state);

    refused(&privacy, "DELETE FROM history").await;
    refused(&privacy, "DELETE FROM work_plan_execution").await;
    refused(&privacy, "UPDATE work_plan_execution SET record = '{}'").await;
    refused(&privacy, "SELECT * FROM item_execution").await;
    assert_eq!(1, rows(&owner).await, "the history keeps its rows");
}

/// Reads the cluster identity as the start check does.
const CLUSTER_IDENTITY: &str = "SELECT system_identifier, \
     pg_split_walfile_name(pg_walfile_name(pg_current_wal_lsn())) FROM pg_control_system()";

#[tokio::test]
async fn three_roles_read_the_journal_head_and_the_cluster_identity() {
    if !admitted("three_roles_read_the_journal_head_and_the_cluster_identity") {
        return;
    }
    let (postgres, owner) = migrated().await;
    for group in [
        "ferrotask_application",
        "ferrotask_signer",
        "ferrotask_privacy",
    ] {
        let role = login_as(&postgres, &owner, group).await;
        run(&role, CLUSTER_IDENTITY).await.unwrap();
        run(
            &role,
            "SELECT seq FROM journal_head; SELECT state FROM safe_mode",
        )
        .await
        .unwrap();
        run(&role, "UPDATE journal_head SET seq = seq")
            .await
            .unwrap();
    }
    let retention = login_as(&postgres, &owner, "ferrotask_retention").await;
    refused(&retention, "SELECT seq FROM journal_head").await;
    refused(&retention, "UPDATE journal_head SET seq = seq").await;
}

/// The SQL literal of the entry hash of the entry at `seq`.
fn entry_hash(seq: i64) -> String {
    format!("decode(lpad(to_hex({seq}), 64, '0'), 'hex')")
}

/// One journal entry at `seq`, as `role` signs it.
fn entry(seq: i64, role: &str) -> String {
    let prev = if seq == 1 {
        "NULL".to_owned()
    } else {
        "decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex')"
            .to_owned()
    };
    let key_id = signed().key_id();
    let signature = signed().signature();
    let hash = entry_hash(seq);
    format!(
        "INSERT INTO journal_outbox (seq, prev_hash, cluster_system_identifier, cluster_timeline, \
         signing_role, entry, signature, entry_hash, key_id, signature_algorithm, hash_algorithm) \
         VALUES ({seq}, {prev}, 7, 1, '{role}', '\\x00', {signature}, {hash}, \
         {key_id}, 'openpgp-v6-id30', 'sha-256')"
    )
}

#[tokio::test]
async fn the_outbox_takes_entries_and_each_publisher_marks_them() {
    if !admitted("the_outbox_takes_entries_and_each_publisher_marks_them") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let retention = login_as(&postgres, &owner, "ferrotask_retention").await;
    run(&application, entry(1, "application")).await.unwrap();
    run(&signer, entry(2, "signer")).await.unwrap();
    run(&privacy, entry(3, "privacy")).await.unwrap();
    refused(&retention, &entry(4, "application")).await;
    let error = run(&privacy, entry(3, "privacy")).await.unwrap_err();
    assert_eq!("23505", sqlstate(&error), "a sequence is written once");

    for (publisher, seq) in [(&signer, 2), (&privacy, 3)] {
        run(
            publisher,
            "SELECT seq, entry FROM journal_outbox WHERE published_at IS NULL",
        )
        .await
        .unwrap();
        refused(
            publisher,
            &format!("UPDATE journal_outbox SET entry = '\\x01' WHERE seq = {seq}"),
        )
        .await;
        run(
            publisher,
            format!("UPDATE journal_outbox SET published_at = now() WHERE seq = {seq}"),
        )
        .await
        .unwrap();
    }
    refused(&retention, "SELECT seq FROM journal_outbox").await;
    refused(
        &application,
        "UPDATE journal_outbox SET entry = '\\x01' WHERE seq = 1",
    )
    .await;
    refused(&application, "DELETE FROM journal_outbox").await;
    run(
        &application,
        "UPDATE journal_outbox SET published_at = now() WHERE seq = 1",
    )
    .await
    .unwrap();
    refused(
        &application,
        "UPDATE journal_outbox SET published_at = now() WHERE seq = 1",
    )
    .await;

    run(
        &signer,
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq, \
         entered_by) VALUES ('entered', 2, decode(repeat('ee', 32), 'hex'), 1, 3, 'replica')",
    )
    .await
    .unwrap();
    refused(
        &privacy,
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq, \
         entered_by) VALUES ('entered', 3, decode(repeat('ee', 32), 'hex'), 1, 3, 'replica')",
    )
    .await;
}

#[tokio::test]
async fn the_application_role_holds_no_candidate_and_no_priority_change() {
    if !admitted("the_application_role_holds_no_candidate_and_no_priority_change") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    two_subjects(&application).await;
    refused(&application, "SELECT * FROM erasure_candidate").await;
    refused(
        &application,
        "INSERT INTO erasure_candidate (key_id, existence) \
         VALUES ('00000000-0000-4000-8000-0000000000aa', 'unknown')",
    )
    .await;
    run(&application, "DELETE FROM timer; DELETE FROM subscription")
        .await
        .unwrap();
    refused(
        &application,
        "UPDATE worklist_priority SET priority = 'stat'",
    )
    .await;
    let error = run(
        &application,
        "INSERT INTO worklist_priority (execution_id, task_execution_id, artefact_hash, decision_record, kind) \
         VALUES ('00000000-0000-4000-8000-0000000000a1', '00000000-0000-4000-8000-0000000000a1', decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'd2', 'reset')",
    )
    .await
    .unwrap_err();
    assert_eq!("23514", sqlstate(&error), "a reset names its journal entry");
    run(
        &application,
        "INSERT INTO worklist_priority (execution_id, task_execution_id, artefact_hash, decision_record, kind, journal_entry) \
         VALUES ('00000000-0000-4000-8000-0000000000a1', '00000000-0000-4000-8000-0000000000a1', decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'd2', 'reset', \
         decode(repeat('ee', 32), 'hex'))",
    )
    .await
    .unwrap();
    run(
        &application,
        "UPDATE subject_key SET ehr_index = decode(repeat('33', 32), 'hex'), lookup_key_id = 'lookup-2', \
         ehr_index_algorithm = 'hmac-sha-256' \
         WHERE key_id = '00000000-0000-4000-8000-0000000000aa'",
    )
    .await
    .unwrap();
    refused(&application, "UPDATE subject_key SET wrapped_key = '\\x02'").await;
    refused(&application, "DELETE FROM journal_head").await;
    refused(&application, "DELETE FROM worklist_priority").await;
    refused(&application, "DELETE FROM contest").await;
    refused(
        &application,
        "UPDATE contest_outcome SET outcome = 'upheld'",
    )
    .await;
}

/// One settings row under the journal entry `seq`.
fn setting(seq: i64, state: &str) -> String {
    let approver = if state == "approved" { "'a2'" } else { "NULL" };
    format!(
        "INSERT INTO setting (setting_group, schema_version, value, state, proposer, approver, \
         journal_seq, journal_entry) \
         VALUES ('limits', 1, '{{}}'::jsonb, '{state}', 'a1', {approver}, {seq}, {})",
        entry_hash(seq)
    )
}

#[tokio::test]
async fn the_settings_rows_are_appended_by_the_application_and_read_by_the_other_roles() {
    if !admitted("the_settings_rows_are_appended_by_the_application_and_read_by_the_other_roles") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let retention = login_as(&postgres, &owner, "ferrotask_retention").await;
    run(&application, entry(1, "application")).await.unwrap();
    run(&application, setting(1, "approved")).await.unwrap();
    run(&application, "SELECT * FROM setting").await.unwrap();
    run(&retention, "SELECT * FROM setting").await.unwrap();
    run(&privacy, "SELECT * FROM setting").await.unwrap();
    // The signer reads the periods its anchor policy tests (section 8.5).
    run(&signer, "SELECT * FROM setting").await.unwrap();
    refused(
        &application,
        "UPDATE setting SET value = '{\"x\":1}'::jsonb",
    )
    .await;
    refused(&application, "DELETE FROM setting").await;
    refused(&owner, "UPDATE setting SET state = 'refused'").await;
    refused(&owner, "DELETE FROM setting").await;
    refused(&retention, &setting(1, "approved")).await;
    refused(&privacy, &setting(1, "approved")).await;
    run(&signer, "SELECT * FROM setting").await.unwrap();
    refused(&signer, &setting(1, "approved")).await;
    let error = run(&application, setting(2, "approved")).await.unwrap_err();
    assert_eq!(
        "23503",
        sqlstate(&error),
        "a row names a journal entry that exists"
    );
    let error = run(&application, setting(1, "refused")).await.unwrap_err();
    assert_eq!("23514", sqlstate(&error), "a refusal decides a proposal");
    let proposal: i64 = sqlx::query_scalar("SELECT id FROM setting")
        .fetch_one(owner.pool())
        .await
        .unwrap();
    let decided = |refuser: &str| {
        format!(
            "INSERT INTO setting (setting_group, schema_version, value, state, proposal, proposer, refuser, \
             journal_seq, journal_entry) \
             VALUES ('limits', 1, '{{}}'::jsonb, 'refused', {proposal}, 'a1', {refuser}, 1, {})",
            entry_hash(1)
        )
    };
    let error = run(&application, decided("NULL")).await.unwrap_err();
    assert_eq!(
        "setting_refused_by_someone",
        constraint(&error),
        "a refusal names its refuser"
    );
    run(&application, decided("'a2'")).await.unwrap();
}
