-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The grants of the four roles (docs/architecture.md section 8.5), and the
-- row-level policies that limit the privacy role's deletes to the instances
-- of the subject being erased. No specification governs this: our own
-- design.

REVOKE ALL ON ALL TABLES IN SCHEMA public FROM PUBLIC;

-- The application role: `ferrotask serve`. No UPDATE or DELETE on the
-- history, the anchor tables, subject_key or worklist_priority, and no
-- access to erasure_candidate.
GRANT SELECT, INSERT ON artefact, approval, automation_grant, deployment, halt, user_mapping
  TO ferrotask_application;
GRANT SELECT, INSERT ON subject_key, history, worklist_priority TO ferrotask_application;
GRANT SELECT, INSERT, UPDATE ON plan_instance, task_state, timer, commit_point, subscription, feed_position
  TO ferrotask_application;
GRANT SELECT, INSERT, UPDATE, DELETE ON worklist_item TO ferrotask_application;
GRANT INSERT ON erasure_request TO ferrotask_application;

-- The signer role: `ferrotask anchor sign` and `ferrotask restore-anchor`.
GRANT SELECT ON history TO ferrotask_signer;
GRANT SELECT, INSERT ON history_anchor, head_checkpoint, restore_epoch TO ferrotask_signer;

-- The retention role: `ferrotask retention run`.
GRANT SELECT ON history_anchor TO ferrotask_retention;
GRANT SELECT, DELETE ON history TO ferrotask_retention;

-- The privacy role: `ferrotask erasure run`, `erasure reconcile`,
-- `erasure confirm` and `erasure dismiss`, exactly as section 8.5 lists.
GRANT SELECT ON subject_key, plan_instance, history TO ferrotask_privacy;
GRANT DELETE ON subject_key TO ferrotask_privacy;
GRANT UPDATE (plan_state) ON plan_instance TO ferrotask_privacy;
GRANT DELETE ON task_state, timer, commit_point, subscription, worklist_item, worklist_priority
  TO ferrotask_privacy;
GRANT SELECT, INSERT, DELETE ON erasure_request TO ferrotask_privacy;
GRANT SELECT, INSERT ON erasure_candidate TO ferrotask_privacy;
GRANT UPDATE (decision, decided_by, decided_at, reason, confirm_reference) ON erasure_candidate
  TO ferrotask_privacy;
GRANT INSERT ON history TO ferrotask_privacy;

-- The subject being erased: the erasure sets ferrotask.erasing_key to the
-- key id of the subject_key row it destroys, for its own transaction
-- (SET LOCAL), and the privacy role's deletes reach only that subject's
-- instances. Unset, they reach nothing.
CREATE FUNCTION erasing_instances() RETURNS SETOF uuid
LANGUAGE sql STABLE
BEGIN ATOMIC
  SELECT instance_id FROM plan_instance
  WHERE key_id = nullif(current_setting('ferrotask.erasing_key', true), '')::uuid;
END;

DO $policies$
DECLARE
  table_name text;
BEGIN
  FOREACH table_name IN ARRAY ARRAY[
    'task_state', 'timer', 'commit_point', 'subscription', 'worklist_item', 'worklist_priority'
  ] LOOP
    EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', table_name);
    EXECUTE format(
      'CREATE POLICY %I ON %I FOR ALL TO ferrotask_application USING (true) WITH CHECK (true)',
      table_name || '_application', table_name
    );
    EXECUTE format(
      'CREATE POLICY %I ON %I FOR DELETE TO ferrotask_privacy USING (instance_id IN (SELECT erasing_instances()))',
      table_name || '_erasure', table_name
    );
  END LOOP;
END
$policies$;
