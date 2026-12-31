// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Each group role holds exactly the privileges of the section 8.5 table,
//! read from the catalog, and an A2b grant is looked up by its artefact hash
//! and its OPT hashes.

use ferrotask_store::store::ROLES;

use crate::support::{admitted, login_as, migrated, run};

/// Every privilege a group role holds, one `role object privilege` line
/// each: tables, columns (`table.column`), functions (`name()`) and the
/// schema.
const HELD: &str = "\
SELECT g.role || ' ' || g.object || ' ' || g.privilege FROM ( \
  SELECT r.rolname AS role, c.relname::text AS object, a.privilege_type AS privilege \
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
  CROSS JOIN LATERAL aclexplode(c.relacl) a JOIN pg_roles r ON r.oid = a.grantee \
  WHERE n.nspname = 'public' \
  UNION ALL \
  SELECT r.rolname, c.relname || '.' || t.attname, a.privilege_type \
  FROM pg_attribute t JOIN pg_class c ON c.oid = t.attrelid \
  JOIN pg_namespace n ON n.oid = c.relnamespace \
  CROSS JOIN LATERAL aclexplode(t.attacl) a JOIN pg_roles r ON r.oid = a.grantee \
  WHERE n.nspname = 'public' AND NOT t.attisdropped \
  UNION ALL \
  SELECT r.rolname, p.proname || '()', a.privilege_type \
  FROM pg_proc p CROSS JOIN LATERAL aclexplode(p.proacl) a JOIN pg_roles r ON r.oid = a.grantee \
  UNION ALL \
  SELECT r.rolname, 'schema ' || n.nspname, a.privilege_type \
  FROM pg_namespace n CROSS JOIN LATERAL aclexplode(n.nspacl) a JOIN pg_roles r ON r.oid = a.grantee \
) g WHERE g.role = ANY($1) ORDER BY 1";

/// The application role's privileges (section 8.5), beside the columns of
/// the migration table its readiness check reads.
const APPLICATION: &[(&str, &[&str])] = &[
    ("_sqlx_migrations.checksum", &["SELECT"]),
    ("_sqlx_migrations.success", &["SELECT"]),
    ("_sqlx_migrations.version", &["SELECT"]),
    ("action_offer", &["INSERT", "SELECT"]),
    ("action_offer.state", &["UPDATE"]),
    ("appointment", &["INSERT", "SELECT", "UPDATE"]),
    ("approval", &["INSERT", "SELECT"]),
    ("artefact", &["INSERT", "SELECT"]),
    ("artefact_dependency", &["INSERT", "SELECT"]),
    ("artefact_lifecycle", &["INSERT", "SELECT"]),
    ("artefact_template", &["INSERT", "SELECT"]),
    ("automation_grant", &["INSERT", "SELECT"]),
    ("cds_jti", &["DELETE", "INSERT", "SELECT", "UPDATE"]),
    ("commit_point", &["INSERT", "SELECT", "UPDATE"]),
    ("contest", &["INSERT", "SELECT"]),
    ("contest_outcome", &["INSERT", "SELECT"]),
    ("context_value", &["INSERT", "SELECT", "UPDATE"]),
    ("compiled_program", &["INSERT", "SELECT"]),
    ("deployment", &["INSERT", "SELECT"]),
    ("dispatch", &["INSERT", "SELECT", "UPDATE"]),
    ("erase_event_pending", &["DELETE", "INSERT", "SELECT"]),
    ("erased_member", &["DELETE", "SELECT"]),
    ("erased_member.erased_at", &["UPDATE"]),
    ("erasure_replay_missing", &["SELECT"]),
    ("erasure_request", &["INSERT"]),
    ("event_delivery", &["INSERT", "SELECT"]),
    ("event_delivery.attempts", &["UPDATE"]),
    ("event_delivery.delivered_seq", &["UPDATE"]),
    ("event_delivery.next_attempt_at", &["UPDATE"]),
    ("event_subscription", &["INSERT", "SELECT"]),
    ("event_subscription.ended_at", &["UPDATE"]),
    ("event_subscription.row_version", &["UPDATE"]),
    ("event_subscription_subject", &["INSERT", "SELECT"]),
    ("feed_position", &["INSERT", "SELECT", "UPDATE"]),
    ("halt", &["INSERT", "SELECT"]),
    ("head_checkpoint", &["SELECT"]),
    ("change_set", &["INSERT", "SELECT"]),
    ("change_set_member", &["INSERT", "SELECT"]),
    ("history", &["INSERT", "SELECT"]),
    ("history_segment", &["INSERT", "SELECT"]),
    ("history_segment.ends_execution", &["UPDATE"]),
    ("history_segment.last_seq", &["UPDATE"]),
    ("history_anchor", &["SELECT"]),
    ("hold", &["INSERT", "SELECT", "UPDATE"]),
    ("hook_card", &["INSERT", "SELECT"]),
    ("hook_feedback", &["INSERT", "SELECT"]),
    ("hook_suggestion", &["INSERT", "SELECT"]),
    ("item_execution", &["INSERT", "SELECT", "UPDATE"]),
    ("journal_entry_superseded()", &["EXECUTE"]),
    ("journal_head", &["SELECT", "UPDATE"]),
    ("journal_outbox", &["INSERT", "SELECT"]),
    ("journal_outbox.published_at", &["UPDATE"]),
    ("journal_refused", &["INSERT", "SELECT"]),
    ("lookup_key", &["SELECT", "UPDATE"]),
    ("lost_instance", &["INSERT", "SELECT"]),
    ("occurrence", &["DELETE", "INSERT", "SELECT"]),
    ("dispatch_due", &["DELETE", "INSERT", "SELECT"]),
    ("dispatch_due.held_version", &["UPDATE"]),
    ("reevaluation", &["DELETE", "INSERT", "SELECT"]),
    ("reevaluation.marked_at", &["UPDATE"]),
    ("pg_control_system()", &["EXECUTE"]),
    ("poll_position", &["INSERT", "SELECT", "UPDATE"]),
    ("proposal", &["INSERT", "SELECT", "UPDATE"]),
    ("restore_epoch", &["SELECT"]),
    ("result_held()", &["EXECUTE"]),
    ("safe_mode", &["INSERT", "SELECT"]),
    ("schema public", &["USAGE"]),
    ("scope", &["INSERT", "SELECT", "UPDATE"]),
    ("setting", &["INSERT", "SELECT"]),
    ("sink_reading", &["INSERT", "SELECT", "UPDATE"]),
    ("subject_key", &["INSERT", "SELECT"]),
    ("subject_key_link", &["INSERT", "SELECT"]),
    ("subject_key.ehr_index", &["UPDATE"]),
    ("subject_key.ehr_index_algorithm", &["UPDATE"]),
    ("subject_key.lookup_key_id", &["UPDATE"]),
    ("subscription", &["DELETE", "INSERT", "SELECT", "UPDATE"]),
    ("suspension", &["DELETE", "INSERT", "SELECT"]),
    ("task_plan_execution", &["INSERT", "SELECT", "UPDATE"]),
    ("template", &["INSERT", "SELECT"]),
    ("timer", &["DELETE", "INSERT", "SELECT", "UPDATE"]),
    ("timer_rearm", &["INSERT", "SELECT"]),
    ("unattended_act", &["INSERT", "SELECT"]),
    ("user_mapping", &["INSERT", "SELECT"]),
    ("watch", &["INSERT", "SELECT"]),
    ("watch.disarmed_at", &["UPDATE"]),
    ("watch.stale_at", &["UPDATE"]),
    ("watch_reread", &["DELETE", "INSERT", "SELECT"]),
    ("work_plan_execution", &["INSERT", "SELECT", "UPDATE"]),
    ("worklist_item", &["DELETE", "INSERT", "SELECT", "UPDATE"]),
];

/// The signer role's privileges (section 8.5).
const SIGNER: &[(&str, &[&str])] = &[
    ("approval", &["SELECT"]),
    ("automation_grant", &["SELECT"]),
    ("deployment", &["SELECT"]),
    ("halt", &["SELECT"]),
    ("head_checkpoint", &["INSERT", "SELECT"]),
    ("head_checkpoint.published_at", &["UPDATE"]),
    ("history", &["SELECT"]),
    ("history_segment", &["SELECT"]),
    ("history_anchor", &["INSERT", "SELECT"]),
    ("journal_entry_superseded()", &["EXECUTE"]),
    ("journal_head", &["SELECT", "UPDATE"]),
    ("journal_outbox", &["INSERT", "SELECT"]),
    ("journal_outbox.published_at", &["UPDATE"]),
    ("journal_outbox.superseded_by", &["UPDATE"]),
    ("journal_refused", &["SELECT"]),
    ("lost_instance", &["SELECT"]),
    ("pg_control_system()", &["EXECUTE"]),
    ("restore_epoch", &["INSERT", "SELECT"]),
    ("restore_epoch.published_at", &["UPDATE"]),
    ("result_held()", &["EXECUTE"]),
    ("safe_mode", &["INSERT", "SELECT"]),
    ("schema public", &["USAGE"]),
    ("setting", &["SELECT"]),
    ("user_mapping", &["SELECT"]),
];

/// The retention role's privileges (section 8.5).
const RETENTION: &[(&str, &[&str])] = &[
    ("history", &["DELETE", "SELECT"]),
    ("history_anchor", &["SELECT"]),
    ("history_segment", &["DELETE", "SELECT"]),
    ("hook_card", &["DELETE", "SELECT"]),
    ("hook_feedback", &["DELETE", "SELECT"]),
    ("hook_suggestion", &["DELETE", "SELECT"]),
    ("action_offer", &["DELETE", "SELECT"]),
    ("journal_entry_superseded()", &["EXECUTE"]),
    ("result_held()", &["EXECUTE"]),
    ("schema public", &["USAGE"]),
    ("setting", &["SELECT"]),
];

/// The privacy role's privileges (section 8.5).
const PRIVACY: &[(&str, &[&str])] = &[
    ("appointment", &["DELETE"]),
    ("change_set_member", &["DELETE"]),
    ("commit_point", &["DELETE"]),
    ("context_value", &["DELETE"]),
    ("context_value.names_uid", &["UPDATE"]),
    ("dispatch", &["DELETE"]),
    ("erased_member", &["INSERT"]),
    ("erasing_keys()", &["EXECUTE"]),
    ("erasing_members()", &["EXECUTE"]),
    ("erasure_candidate", &["INSERT", "SELECT"]),
    ("erasure_candidate.confirm_reference", &["UPDATE"]),
    ("erasure_candidate.decided_at", &["UPDATE"]),
    ("erasure_candidate.decided_by", &["UPDATE"]),
    ("erasure_candidate.decision", &["UPDATE"]),
    ("erasure_candidate.decision_journal_entry", &["UPDATE"]),
    ("erasure_candidate.reason", &["UPDATE"]),
    ("erasure_replay_missing", &["INSERT", "SELECT"]),
    ("erasure_request", &["DELETE", "INSERT", "SELECT"]),
    ("history", &["INSERT", "SELECT"]),
    ("history_segment", &["INSERT", "SELECT"]),
    ("history_segment.ends_execution", &["UPDATE"]),
    ("history_segment.last_seq", &["UPDATE"]),
    ("hold", &["DELETE"]),
    ("hold_erasing_keys()", &["EXECUTE"]),
    ("item_execution", &["DELETE"]),
    ("journal_entry_superseded()", &["EXECUTE"]),
    ("journal_head", &["SELECT", "UPDATE"]),
    ("journal_outbox", &["INSERT", "SELECT"]),
    ("journal_outbox.published_at", &["UPDATE"]),
    ("journal_refused", &["SELECT"]),
    ("occurrence", &["DELETE"]),
    ("pg_control_system()", &["EXECUTE"]),
    ("proposal", &["DELETE"]),
    ("result_held()", &["EXECUTE"]),
    ("safe_mode", &["SELECT"]),
    ("schema public", &["USAGE"]),
    ("scope", &["DELETE"]),
    ("setting", &["SELECT"]),
    ("subject_key", &["DELETE", "SELECT"]),
    ("subject_key_link", &["DELETE", "SELECT"]),
    ("subscription", &["DELETE"]),
    ("suspension", &["DELETE"]),
    ("task_plan_execution", &["DELETE"]),
    ("timer", &["DELETE"]),
    ("tombstone_member()", &["EXECUTE"]),
    ("watch", &["DELETE"]),
    ("watch_reread", &["DELETE"]),
    ("work_plan_execution", &["SELECT"]),
    ("work_plan_execution.row_version", &["UPDATE"]),
    ("work_plan_execution.status", &["UPDATE"]),
    ("worklist_item", &["DELETE"]),
];

/// The expected lines of [`HELD`], sorted as the query sorts them.
fn expected() -> Vec<String> {
    let mut lines = Vec::new();
    for (role, grants) in [
        ("ferrotask_application", APPLICATION),
        ("ferrotask_signer", SIGNER),
        ("ferrotask_retention", RETENTION),
        ("ferrotask_privacy", PRIVACY),
    ] {
        for (object, privileges) in grants {
            for privilege in *privileges {
                lines.push(format!("{role} {object} {privilege}"));
            }
        }
    }
    lines.sort();
    lines
}

#[tokio::test]
async fn each_role_holds_exactly_the_privileges_of_section_8_5() {
    if !admitted("each_role_holds_exactly_the_privileges_of_section_8_5") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let mut held: Vec<String> = sqlx::query_scalar(HELD)
        .bind(ROLES.as_slice())
        .fetch_all(owner.pool())
        .await
        .unwrap();
    held.sort();
    assert_eq!(expected(), held, "the roles hold the section 8.5 grants");
}

#[tokio::test]
async fn the_application_stores_opts_and_programs_and_reads_the_lookup_key() {
    if !admitted("the_application_stores_opts_and_programs_and_reads_the_lookup_key") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    run(
        &application,
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), 'cds', 'demo', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', \
         decode(repeat('ee', 32), 'hex')); \
         INSERT INTO template (content_hash, template_id, content) \
         VALUES (decode(repeat('cc', 32), 'hex'), 'demo.opt', '\\x3c3e'); \
         INSERT INTO compiled_program (artefact_hash, template_hashes, engine_version, program) \
         VALUES (decode('44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a', 'hex'), ARRAY[decode(repeat('cc', 32), 'hex')], '0.0.1', '\\x00'); \
         SELECT content FROM template; SELECT program FROM compiled_program; SELECT lookup_key_id FROM lookup_key",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_grant_is_looked_up_by_its_artefact_and_opt_hashes() {
    if !admitted("a_grant_is_looked_up_by_its_artefact_and_opt_hashes") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT a.attname::text FROM pg_index i \
         JOIN pg_class c ON c.oid = i.indexrelid \
         CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS k(attnum, position) \
         JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.attnum \
         WHERE c.relname = 'automation_grant_by_artefact_and_templates' ORDER BY k.position",
    )
    .fetch_all(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        vec!["artefact_hash", "template_hashes", "grant_id"],
        columns,
        "the grant index leads with the artefact hash and the OPT hashes"
    );
}
