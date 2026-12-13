// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The keys and constraints of section 8.1, and the approval rules of
//! section 10.2.

use ferrotask_store::store::Store;

use crate::support::{admitted, constraint, login_as, migrated, run, sqlstate};

/// The SQLSTATE of a refused check.
const CHECK_VIOLATION: &str = "23514";

const ARTEFACT: &str =
    "decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex')";
const ANONYMOUS: &str = "sha256('\\x7b7e'::bytea)";

async fn upload(store: &Store) {
    for (hash, canonical, authors) in [
        (ARTEFACT, "\\x7b7d", "ARRAY['author']"),
        (ANONYMOUS, "\\x7b7e", "ARRAY[]::text[]"),
    ] {
        let statement = format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES ({hash}, 'cds', 'demo', '1.0.0', '{canonical}', {authors}, 'uploader', decode(repeat('ee', 32), 'hex'))"
        );
        run(store, statement).await.unwrap();
    }
}

fn grant(hash: &str, approver: &str, art22: &str, art9: &str) -> String {
    format!(
        "INSERT INTO automation_grant (artefact_hash, state, actions, approver, reason, risk_reference, \
         art22_ground, art9_ground, measures_reference, dpia_reference, journal_entry, template_hashes) \
         VALUES ({hash}, 'enabled', ARRAY['score'], '{approver}', 'reason', 'risk-1', '{art22}', '{art9}', \
         'measures-1', 'dpia-1', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])"
    )
}

async fn refused_by(store: &Store, statement: &str, name: &str) {
    let error = run(store, statement.to_owned()).await.unwrap_err();
    assert_eq!(CHECK_VIOLATION, sqlstate(&error), "{statement}");
    assert_eq!(name, constraint(&error), "{statement}");
}

#[tokio::test]
async fn an_approver_never_uploaded_or_wrote_the_artefact() {
    if !admitted("an_approver_never_uploaded_or_wrote_the_artefact") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application).await;
    let approval = |approver: &str| {
        format!(
            "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES ({ARTEFACT}, 'approved', '{approver}', 'clinical-approver', 'ok', 'risk-1', '{{\"out\": \"score\"}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])"
        )
    };
    refused_by(&application, &approval("uploader"), "approver_not_uploader").await;
    run(&application, approval("approver")).await.unwrap();
    refused_by(
        &application,
        &grant(ARTEFACT, "uploader", "explicit_consent", "explicit_consent"),
        "approver_not_uploader",
    )
    .await;
    refused_by(
        &application,
        &grant(ARTEFACT, "author", "explicit_consent", "explicit_consent"),
        "approver_not_author",
    )
    .await;
    refused_by(
        &application,
        &grant(
            ANONYMOUS,
            "approver",
            "explicit_consent",
            "explicit_consent",
        ),
        "grant_needs_author",
    )
    .await;
    refused_by(
        &application,
        &grant(ARTEFACT, "approver", "c", "explicit_consent"),
        "automation_grant_art22_ground_check",
    )
    .await;
    refused_by(
        &application,
        &grant(ARTEFACT, "approver", "contract", "g"),
        "automation_grant_art9_ground_check",
    )
    .await;
    for art22 in ["contract", "law", "explicit_consent"] {
        for art9 in ["explicit_consent", "substantial_public_interest"] {
            run(&application, grant(ARTEFACT, "approver", art22, art9))
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn an_action_class_outside_the_closed_list_is_refused() {
    if !admitted("an_action_class_outside_the_closed_list_is_refused") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    upload(&application).await;
    let statement = format!(
        "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
         VALUES ({ARTEFACT}, 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{\"out\": \"prescribe\"}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])"
    );
    let error = run(&application, statement).await.unwrap_err();
    assert_eq!(CHECK_VIOLATION, sqlstate(&error));
    let grant_beyond_a2b =
        grant(ARTEFACT, "approver", "b", "g").replace("ARRAY['score']", "ARRAY['order']");
    let error = run(&application, grant_beyond_a2b).await.unwrap_err();
    assert_eq!(
        CHECK_VIOLATION,
        sqlstate(&error),
        "a grant names A2b actions only"
    );
}

#[tokio::test]
async fn a_user_mapping_takes_a_second_administrator() {
    if !admitted("a_user_mapping_takes_a_second_administrator") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let row = |version: i32, state: &str, by: &str| {
        format!(
            "INSERT INTO user_mapping (mapping_id, version, client_iss, user_id, cdr_subject, state, set_by, journal_entry) \
             VALUES ('00000000-0000-4000-8000-0000000000cc', {version}, 'https://ehr.example', 'u1', 'cdr-u1', '{state}', '{by}', decode(repeat('ee', 32), 'hex'))"
        )
    };
    refused_by(
        &application,
        &row(1, "approved", "admin-a"),
        "mapping_approval_needs_proposal",
    )
    .await;
    run(&application, row(1, "proposed", "admin-a"))
        .await
        .unwrap();
    refused_by(
        &application,
        &row(2, "approved", "admin-a"),
        "mapping_approver_not_proposer",
    )
    .await;
    run(&application, row(2, "approved", "admin-b"))
        .await
        .unwrap();
}

#[tokio::test]
async fn an_erasure_candidate_is_decided_once_with_a_reason_or_a_reference() {
    if !admitted("an_erasure_candidate_is_decided_once_with_a_reason_or_a_reference") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    refused_by(
        &privacy,
        "INSERT INTO erasure_candidate (key_id, existence, cdr_audit_reference) \
         VALUES ('00000000-0000-4000-8000-0000000000bb', 'unknown', 'audit-1')",
        "erasure_candidate_deletion_only_when_deleted",
    )
    .await;
    run(
        &privacy,
        "INSERT INTO erasure_candidate (key_id, existence, cdr_deleted_at, cdr_audit_reference) \
         VALUES ('00000000-0000-4000-8000-0000000000bb', 'deleted', now(), 'audit-1')",
    )
    .await
    .unwrap();
    refused_by(
        &privacy,
        "UPDATE erasure_candidate SET decision = 'dismissed', decided_by = 'dpo', decided_at = now(), \
         decision_journal_entry = decode(repeat('ee', 32), 'hex')",
        "erasure_candidate_dismissal_reason",
    )
    .await;
    refused_by(
        &privacy,
        "UPDATE erasure_candidate SET decision = 'confirmed', decided_by = 'dpo', decided_at = now(), \
         decision_journal_entry = decode(repeat('ee', 32), 'hex')",
        "erasure_candidate_confirm_reference",
    )
    .await;
    run(
        &privacy,
        "UPDATE erasure_candidate SET decision = 'confirmed', decided_by = 'dpo', decided_at = now(), \
         confirm_reference = 'audit-1', decision_journal_entry = decode(repeat('ee', 32), 'hex')",
    )
    .await
    .unwrap();
    refused_by(
        &privacy,
        "UPDATE erasure_candidate SET decision = 'dismissed', decided_by = 'dpo', decided_at = now(), \
         reason = 'r', confirm_reference = NULL, decision_journal_entry = decode(repeat('ee', 32), 'hex')",
        "erasure_candidate_decided_once",
    )
    .await;
}

#[tokio::test]
async fn every_control_plane_change_names_its_journal_entry() {
    if !admitted("every_control_plane_change_names_its_journal_entry") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    upload(&application).await;
    for statement in [
        "INSERT INTO halt (scope, halted, set_by, reason) VALUES ('global', true, 'operator', 'recall')",
        "INSERT INTO erasure_request (key_id, origin) \
         VALUES ('00000000-0000-4000-8000-0000000000aa', 'privacy_request')",
    ] {
        let error = run(&application, statement).await.unwrap_err();
        assert_eq!(
            "23502",
            sqlstate(&error),
            "{statement} names no journal entry"
        );
    }
    run(
        &privacy,
        "INSERT INTO erasure_candidate (key_id, existence) \
         VALUES ('00000000-0000-4000-8000-0000000000bb', 'unknown')",
    )
    .await
    .unwrap();
    refused_by(
        &privacy,
        "UPDATE erasure_candidate SET decision = 'dismissed', decided_by = 'dpo', decided_at = now(), reason = 'r'",
        "erasure_candidate_decision_journalled",
    )
    .await;
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_name = 'commit_point' AND column_name = 'origin'",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    assert!(columns.is_empty(), "commit_point holds engine commits only");
    let pins: String = sqlx::query_scalar(
        "SELECT column_default FROM information_schema.columns \
         WHERE table_name = 'worklist_priority' AND column_name = 'pins'",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        "false", pins,
        "a priority row pins nothing unless it says so"
    );
    // NOTE: CDS 3.0.0 draft master09, Priority_class: a priority is a code of the task priority group.
    refused_by(
        &application,
        "INSERT INTO worklist_priority (execution_id, task_execution_id, priority, artefact_hash, decision_record) \
         VALUES (gen_random_uuid(), gen_random_uuid(), '5', decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'd1')",
        "worklist_priority_code",
    )
    .await;
}

#[tokio::test]
async fn the_sixth_review_tables_hold_their_rules() {
    if !admitted("the_sixth_review_tables_hold_their_rules") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let error = run(
        &application,
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256(decode(repeat('00', 1048577), 'hex')), 'cds', 'big', '1', decode(repeat('00', 1048577), 'hex'), \
         ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
    )
    .await
    .unwrap_err();
    assert_eq!(
        CHECK_VIOLATION,
        sqlstate(&error),
        "an upload over 1 MiB is refused"
    );
    assert_eq!("artefact_canonical_size", constraint(&error));
    upload(&application).await;
    let error = run(
        &application,
        "INSERT INTO journal_head (only_row, seq) VALUES (false, 0)",
    )
    .await
    .unwrap_err();
    assert_eq!(
        "42501",
        sqlstate(&error),
        "the application role adds no head row"
    );
    let heads: i64 = sqlx::query_scalar("SELECT count(*) FROM journal_head")
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert_eq!(1, heads, "journal_head holds one row");
    run(
        &application,
        "UPDATE lookup_key SET lookup_key_id = 'lookup-1'",
    )
    .await
    .unwrap();
    let error = run(
        &application,
        "INSERT INTO lookup_key (only_row, lookup_key_id) VALUES (false, 'x')",
    )
    .await
    .unwrap_err();
    assert_eq!("42501", sqlstate(&error), "the lookup key is one row");
    run(
        &application,
        "UPDATE journal_head SET seq = 1, entry_hash = decode(repeat('ee', 32), 'hex'), \
         hash_algorithm = 'sha-256', cluster_system_identifier = 7, cluster_timeline = 1",
    )
    .await
    .unwrap();
    run(
        &application,
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq, \
         entered_by) VALUES ('entered', 1, decode(repeat('ee', 32), 'hex'), 1, 3, 'replica')",
    )
    .await
    .unwrap();
    refused_by(
        &application,
        "INSERT INTO safe_mode (state, journal_seq, journal_entry) VALUES ('lifted', 2, decode(repeat('ee', 32), 'hex'))",
        "safe_mode_lift_names_its_lifter",
    )
    .await;
    refused_by(
        &application,
        "INSERT INTO safe_mode (state, journal_seq, journal_entry, window_store_seq, window_sink_seq) \
         VALUES ('entered', 2, decode(repeat('ee', 32), 'hex'), 1, 3)",
        "safe_mode_entry_window",
    )
    .await;
}

#[tokio::test]
async fn an_artefact_is_keyed_by_its_canonical_bytes_and_only_a_module_keeps_an_authentication() {
    if !admitted(
        "an_artefact_is_keyed_by_its_canonical_bytes_and_only_a_module_keeps_an_authentication",
    ) {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let row = |hash: &str, kind: &str, authentication: &str| {
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authentication, authors, uploader, journal_entry) \
             VALUES ({hash}, '{kind}', 'demo', '1', '\\x7b7d', {authentication}, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))"
        )
    };
    refused_by(
        &application,
        &row("decode(repeat('aa', 32), 'hex')", "cds", "NULL"),
        "artefact_content_hash",
    )
    .await;
    refused_by(
        &application,
        &row(ARTEFACT, "tp", "'\\x7b7d'"),
        "artefact_authentication",
    )
    .await;
    run(&application, row(ARTEFACT, "cds", "'\\x7b7d'"))
        .await
        .unwrap();
}
