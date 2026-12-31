-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The grants of the four roles (docs/architecture.md section 8.5), every
-- one in this file. No specification governs this: our own design.

REVOKE ALL ON ALL TABLES IN SCHEMA public FROM PUBLIC;

-- The application role: `ferrotask serve` and `ferrotask migrate`. No
-- UPDATE or DELETE on the history, the anchor tables or the contests,
-- UPDATE on subject_key only for a lookup-key rotation, which re-writes
-- an index, its lookup key and its algorithm together (section 25.9), and
-- no access to erasure_candidate.
GRANT SELECT, INSERT
  ON artefact, template, artefact_template, artefact_dependency, artefact_lifecycle, compiled_program, approval,
    automation_grant, deployment, halt, user_mapping, subject_key, history, contest,
    contest_outcome, unattended_act, safe_mode, journal_outbox, setting, subject_key_link
  TO ferrotask_application;
GRANT SELECT, INSERT, UPDATE
  ON work_plan_execution, task_plan_execution, item_execution, context_value, scope, commit_point,
    feed_position, poll_position, proposal, hold, appointment, dispatch
  TO ferrotask_application;
-- A history segment is opened and closed beside the appends (section 8.4).
GRANT SELECT, INSERT, UPDATE (last_seq, ends_execution) ON history_segment
  TO ferrotask_application, ferrotask_privacy;
GRANT SELECT, INSERT, UPDATE, DELETE ON timer, subscription, worklist_item
  TO ferrotask_application;
-- A CDS client JWT's jti is recorded once and dropped after its window (section 11.2).
GRANT SELECT, INSERT, UPDATE, DELETE ON cds_jti TO ferrotask_application;
GRANT SELECT, INSERT, DELETE ON reevaluation TO ferrotask_application;
-- NOTE: PostgreSQL SELECT, the locking clause: FOR UPDATE takes UPDATE on one column, here the mark time.
GRANT UPDATE (marked_at) ON reevaluation TO ferrotask_application;
-- A proposed or refused dispatch holds its mark (section 7.6).
GRANT SELECT, INSERT, DELETE ON dispatch_due TO ferrotask_application;
GRANT UPDATE (held_version) ON dispatch_due TO ferrotask_application;
GRANT SELECT, INSERT ON hook_card, hook_suggestion, hook_feedback TO ferrotask_application;
-- An event subscription is ended by an update, and its deliveries move on.
GRANT SELECT, INSERT, UPDATE (ended_at, row_version) ON event_subscription
  TO ferrotask_application;
GRANT SELECT, INSERT ON event_subscription_subject TO ferrotask_application;
GRANT SELECT, INSERT, UPDATE (delivered_seq, attempts, next_attempt_at) ON event_delivery
  TO ferrotask_application;
GRANT SELECT, INSERT, UPDATE (state) ON action_offer TO ferrotask_application;
GRANT SELECT, INSERT, UPDATE (disarmed_at, stale_at) ON watch TO ferrotask_application;
GRANT SELECT, INSERT, DELETE ON watch_reread, occurrence, suspension TO ferrotask_application;
GRANT SELECT, INSERT ON change_set, change_set_member TO ferrotask_application;
GRANT INSERT ON erasure_request TO ferrotask_application;
GRANT SELECT, INSERT, DELETE ON erase_event_pending TO ferrotask_application;
GRANT SELECT, UPDATE ON journal_head, lookup_key TO ferrotask_application;
GRANT UPDATE (ehr_index, lookup_key_id, ehr_index_algorithm) ON subject_key
  TO ferrotask_application;
GRANT UPDATE (published_at) ON journal_outbox TO ferrotask_application;
GRANT SELECT, INSERT ON journal_refused, lost_instance, timer_rearm TO ferrotask_application;
GRANT SELECT, INSERT, UPDATE ON sink_reading TO ferrotask_application;
GRANT SELECT ON erasure_replay_missing TO ferrotask_application;
-- `serve` never holds the schema owner's credential, so it cannot migrate;
-- it reads which migrations the owner applied, and their checksums, and
-- reports the store not ready while one is missing or differs from the one
-- this build carries.
GRANT SELECT (version, checksum, success) ON _sqlx_migrations TO ferrotask_application;

-- The signer role: `ferrotask anchor sign`, `ferrotask restore-anchor` and
-- `ferrotask journal resolve-fork`, and the publisher of its own journal
-- entries. It reads the control-plane tables the state checkpoint restates
-- and writes none of them, and sets the superseded mark of a fork.
GRANT SELECT ON history, history_segment TO ferrotask_signer;
-- The signer reads the retention periods its anchor policy tests.
GRANT SELECT ON setting TO ferrotask_signer;
GRANT SELECT, INSERT ON history_anchor, head_checkpoint, restore_epoch, safe_mode, journal_outbox
  TO ferrotask_signer;
GRANT SELECT, UPDATE ON journal_head TO ferrotask_signer;
GRANT UPDATE (published_at, superseded_by) ON journal_outbox TO ferrotask_signer;
GRANT SELECT ON approval, automation_grant, deployment, halt, setting, user_mapping
  TO ferrotask_signer;
GRANT UPDATE (published_at) ON head_checkpoint, restore_epoch TO ferrotask_signer;
-- `restore-anchor --lost-instances` signs the instances the recovery found.
GRANT SELECT ON lost_instance TO ferrotask_signer;

-- The retention role: `ferrotask retention run`.
GRANT SELECT ON history_anchor, setting TO ferrotask_retention;
GRANT SELECT, DELETE ON history, history_segment TO ferrotask_retention;
GRANT SELECT, DELETE ON hook_card, hook_suggestion, hook_feedback, action_offer TO ferrotask_retention;

-- The application role reads the signed records the signer writes, to
-- verify the chains and the published heads.
GRANT SELECT ON history_anchor, head_checkpoint, restore_epoch TO ferrotask_application;

-- The privacy role: `ferrotask erasure run`, `erasure reconcile`,
-- `erasure confirm` and `erasure dismiss`, exactly as section 8.5 lists,
-- and the publisher of its own journal entries.
GRANT SELECT ON work_plan_execution, safe_mode, setting TO ferrotask_privacy;
GRANT SELECT, DELETE ON subject_key, subject_key_link TO ferrotask_privacy;
GRANT SELECT, INSERT ON history, erasure_candidate, journal_outbox TO ferrotask_privacy;
GRANT UPDATE (status, row_version) ON work_plan_execution TO ferrotask_privacy;
-- An erasure clears the references to the erased subject's results.
GRANT UPDATE (names_uid) ON context_value TO ferrotask_privacy;
GRANT DELETE
  ON task_plan_execution, item_execution, context_value, scope, timer, commit_point, subscription,
    occurrence, watch, watch_reread, worklist_item, proposal, hold, appointment,
    dispatch, suspension, change_set_member
  TO ferrotask_privacy;
GRANT SELECT, INSERT, DELETE ON erasure_request TO ferrotask_privacy;
-- `erasure replay` records each replayed erasure entry whose key is gone.
GRANT SELECT, INSERT ON erasure_replay_missing TO ferrotask_privacy;
GRANT UPDATE (decision, decided_by, decided_at, reason, confirm_reference, decision_journal_entry)
  ON erasure_candidate TO ferrotask_privacy;
GRANT SELECT, UPDATE ON journal_head TO ferrotask_privacy;
GRANT UPDATE (published_at) ON journal_outbox TO ferrotask_privacy;
-- The signer and privacy roles run the check of section 8.5 before they
-- append, which reads the replay's refusals while safe mode is in effect.
GRANT SELECT ON journal_refused TO ferrotask_signer, ferrotask_privacy;

-- The start check reads the cluster identity: the system identifier of the
-- control data, beside the timeline of the current WAL file. PostgreSQL 19
-- lets every role execute pg_control_system(); the grant states the need.
REVOKE ALL ON FUNCTION journal_entry_superseded(bytea) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION journal_entry_superseded(bytea)
  TO ferrotask_application, ferrotask_signer, ferrotask_retention, ferrotask_privacy;
REVOKE ALL ON FUNCTION result_held(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION result_held(uuid)
  TO ferrotask_application, ferrotask_signer, ferrotask_retention, ferrotask_privacy;
GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system()
  TO ferrotask_application, ferrotask_signer, ferrotask_privacy;
REVOKE ALL ON FUNCTION erasing_keys() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION erasing_keys() TO ferrotask_privacy;
REVOKE ALL ON FUNCTION hold_erasing_keys() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION hold_erasing_keys() TO ferrotask_privacy;
REVOKE ALL ON FUNCTION erasing_members() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION erasing_members() TO ferrotask_privacy;
REVOKE ALL ON FUNCTION tombstone_member(uuid, json, text, bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION tombstone_member(uuid, json, text, bigint) TO ferrotask_privacy;
GRANT INSERT ON erased_member TO ferrotask_privacy;
GRANT SELECT, DELETE ON erased_member TO ferrotask_application;
-- Locking a queued member for its step (FOR UPDATE) needs a column's UPDATE.
GRANT UPDATE (erased_at) ON erased_member TO ferrotask_application;
