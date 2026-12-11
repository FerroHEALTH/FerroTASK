-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The per-EHR keys, the current lookup key and the runtime state of plan
-- instances (docs/architecture.md sections 7.3, 7.7, 8.1, 8.3, 8.5, 9.3, 9.4,
-- 10.1 and 25.9).
--
-- Every column that resolves to the subject is sealed: AES-256-GCM under the
-- EHR's key from subject_key, stored as the 12-byte nonce, the ciphertext
-- and the 16-byte tag in one value, so a sealed value is longer than 28
-- bytes. The operational tables reach the EHR only through plan_instance,
-- whose key_id names the key. Every HMAC digest, sealed value and wrapped
-- key names its algorithm, and a check admits only the ids this build
-- knows (section 26). Row-level policies limit the privacy role's deletes
-- to the instances of the subject being erased. No specification governs
-- this: our own design.

-- One key per EHR, found by an HMAC of the EHR id under a deployment
-- secret and stored wrapped under the key-encryption key held outside the
-- store. Inserted by the application role, deleted only by the privacy
-- role's erasure (crypto-shredding). The index names the lookup key it was
-- made under, and the EHR id is kept sealed under the row's own key for a
-- lookup-key rotation (section 25.9).
CREATE TABLE subject_key (
  key_id uuid PRIMARY KEY,
  ehr_index bytea NOT NULL UNIQUE CHECK (octet_length(ehr_index) = 32),
  wrapped_key bytea NOT NULL CHECK (octet_length(wrapped_key) > 0),
  kek_id text NOT NULL CHECK (kek_id <> ''),
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  lookup_key_id text NOT NULL CHECK (lookup_key_id <> ''),
  ehr_id_sealed bytea NOT NULL CHECK (octet_length(ehr_id_sealed) > 28),
  ehr_index_algorithm text NOT NULL,
  CONSTRAINT subject_key_ehr_index_algorithm CHECK (ehr_index_algorithm IN ('hmac-sha-256')),
  wrap_algorithm text NOT NULL,
  CONSTRAINT subject_key_wrap_algorithm CHECK (wrap_algorithm IN ('aes-256-gcm')),
  seal_algorithm text NOT NULL,
  CONSTRAINT subject_key_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm'))
);

-- One row: the id of the current lookup key, changed only by
-- `keys rotate-lookup` under the journal lock (section 25.9). It is unset
-- until the server records the first lookup key it is configured with.
CREATE TABLE lookup_key (
  only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
  lookup_key_id text CHECK (lookup_key_id <> '')
);
INSERT INTO lookup_key (lookup_key_id) VALUES (NULL);

-- key_id carries no foreign key: an erasure destroys the key row, and the
-- instance keeps its ciphertext under a key id that resolves to nothing.
CREATE TABLE plan_instance (
  instance_id uuid PRIMARY KEY,
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  key_id uuid NOT NULL,
  ehr_id_sealed bytea NOT NULL CHECK (octet_length(ehr_id_sealed) > 28),
  plan_state text NOT NULL CHECK (plan_state <> ''),
  materialised jsonb NOT NULL,
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0),
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  seal_algorithm text NOT NULL,
  CONSTRAINT plan_instance_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm'))
);
CREATE INDEX plan_instance_by_key ON plan_instance (key_id);

-- An instance keeps the artefact it was materialised from for its whole
-- life (section 7.2): a new version applies to new instances only.
CREATE FUNCTION refuse_artefact_change() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
BEGIN
  IF NEW.artefact_hash IS DISTINCT FROM OLD.artefact_hash THEN
    RAISE EXCEPTION 'an instance keeps its artefact'
      USING ERRCODE = 'check_violation', CONSTRAINT = 'plan_instance_keeps_artefact';
  END IF;
  RETURN NEW;
END
$refuse$;

CREATE TRIGGER plan_instance_keeps_artefact BEFORE UPDATE ON plan_instance
  FOR EACH ROW EXECUTE FUNCTION refuse_artefact_change();

-- Changed only through the transition table and the allocation
-- operations (section 7.3). owner is the canonical JSON of the PARTY_PROXY
-- that claimed or was assigned the task (PROC 2.0.0 draft, TASK_EXECUTION).
CREATE TABLE task_state (
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  task_path text NOT NULL CHECK (task_path <> ''),
  lifecycle_state text NOT NULL CHECK (lifecycle_state <> ''),
  owner jsonb CHECK (jsonb_typeof(owner) = 'object'),
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0),
  PRIMARY KEY (instance_id, task_path)
);

-- Section 7.5: the execution scopes of an instance. A scope is opened live
-- inside a live enclosing scope of the same instance and left once, with the
-- history sequence of the transaction that left it; a re-run opens new
-- scopes. Only the work plan's scope has no enclosing scope.
CREATE TABLE scope (
  scope_id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  kind text NOT NULL CHECK (
    kind IN ('task_execution', 'branch', 'group', 'task_plan', 'work_plan')
  ),
  path text NOT NULL CHECK (path <> ''),
  execution integer NOT NULL CHECK (execution > 0),
  enclosing_scope uuid,
  decided_branch text CHECK (decided_branch <> ''),
  left_at_seq bigint CHECK (left_at_seq >= 0),
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0),
  opened_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  UNIQUE (scope_id, instance_id),
  UNIQUE (instance_id, kind, path, execution),
  CONSTRAINT scope_encloses_within_its_instance FOREIGN KEY (enclosing_scope, instance_id)
    REFERENCES scope (scope_id, instance_id),
  CONSTRAINT scope_only_the_work_plan_is_outermost CHECK (
    (kind = 'work_plan') = (enclosing_scope IS NULL)
  ),
  CONSTRAINT scope_decides_only_a_group CHECK (decided_branch IS NULL OR kind = 'group')
);
CREATE INDEX scope_live_by_enclosing ON scope (enclosing_scope) WHERE left_at_seq IS NULL;

-- Sections 8.3 and 25.3: the due instant is stored once, as a UTC instant
-- with the local rule it came from (the zone, the local time, the
-- recurrence) for a clock time. The claim and its effect, the fired_at mark
-- and the firing record are written in one transaction; a timer is armed in
-- a live scope, and the transaction that leaves the scope disarms it.
CREATE TABLE timer (
  timer_id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  scope_id uuid NOT NULL,
  kind text NOT NULL CHECK (kind <> ''),
  due_at timestamptz NOT NULL,
  zone text CHECK (zone <> ''),
  local_time timestamp,
  recurrence text CHECK (recurrence <> ''),
  idempotency_key text NOT NULL UNIQUE CHECK (idempotency_key <> ''),
  claimed_by text CHECK (claimed_by <> ''),
  claimed_at timestamptz,
  fired_at timestamptz,
  firing jsonb,
  disarmed_at timestamptz,
  CONSTRAINT timer_armed_in_its_instance FOREIGN KEY (scope_id, instance_id)
    REFERENCES scope (scope_id, instance_id),
  CONSTRAINT timer_local_rule_whole CHECK ((zone IS NULL) = (local_time IS NULL)),
  CONSTRAINT timer_recurs_by_local_rule CHECK (recurrence IS NULL OR local_time IS NOT NULL),
  CONSTRAINT timer_claimed_by_someone CHECK ((claimed_by IS NULL) = (claimed_at IS NULL)),
  CONSTRAINT timer_fired_with_record CHECK ((fired_at IS NULL) = (firing IS NULL)),
  CONSTRAINT timer_fired_when_claimed CHECK (fired_at IS NULL OR claimed_at IS NOT NULL),
  CONSTRAINT timer_disarmed_unclaimed CHECK (disarmed_at IS NULL OR claimed_at IS NULL)
);
CREATE INDEX timer_due ON timer (due_at, timer_id)
  WHERE fired_at IS NULL AND claimed_at IS NULL AND disarmed_at IS NULL;
CREATE INDEX timer_by_instance ON timer (instance_id);
CREATE INDEX timer_armed_by_scope ON timer (scope_id)
  WHERE fired_at IS NULL AND claimed_at IS NULL AND disarmed_at IS NULL;

-- Engine commits alone (section 9.4). A refusal keeps the CDR status, the
-- typed refusal class and the request id, never the CDR's error body
-- (section 25.10).
CREATE TABLE commit_point (
  commit_id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  intent jsonb NOT NULL,
  commit_state text NOT NULL CHECK (
    commit_state IN ('intent', 'committed', 'commit pending', 'held', 'discarded')
  ),
  composition_uid_sealed bytea CHECK (octet_length(composition_uid_sealed) > 28),
  cdr_status smallint CHECK (cdr_status BETWEEN 100 AND 599),
  refusal_class text CHECK (refusal_class <> ''),
  request_id text CHECK (request_id <> ''),
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  seal_algorithm text,
  CONSTRAINT commit_point_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm')),
  CONSTRAINT commit_point_seal_names_its_value CHECK (
    (composition_uid_sealed IS NULL) = (seal_algorithm IS NULL)
  )
);
CREATE INDEX commit_point_by_instance ON commit_point (instance_id);

-- The AQL poll watermarks of an instance and the expressions each change
-- re-evaluates, moved by the scheduler, each armed in a live scope and
-- disarmed with it (section 8.3).
CREATE TABLE subscription (
  subscription_id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  scope_id uuid NOT NULL,
  watermark text,
  expressions jsonb NOT NULL,
  moved_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  disarmed_at timestamptz,
  CONSTRAINT subscription_armed_in_its_instance FOREIGN KEY (scope_id, instance_id)
    REFERENCES scope (scope_id, instance_id)
);
CREATE INDEX subscription_by_instance ON subscription (instance_id);
CREATE INDEX subscription_armed_by_scope ON subscription (scope_id) WHERE disarmed_at IS NULL;

-- Section 7.5: no arm outlives its scope and no scope outlives the scope
-- that encloses it. A scope opens, and an arm is armed, only in a scope
-- that is live once its row is locked, so it waits for a transaction
-- leaving that scope and then sees it left; a timer claimed by a scheduler
-- is fired in the same transaction.
CREATE FUNCTION refuse_arm_outside_live_scope() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  target uuid := (to_jsonb(NEW) ->> TG_ARGV[0])::uuid;
  left_seq bigint;
BEGIN
  IF target IS NULL THEN
    RETURN NEW;
  END IF;
  SELECT left_at_seq INTO left_seq FROM scope WHERE scope_id = target FOR SHARE;
  IF left_seq IS NOT NULL THEN
    RAISE EXCEPTION 'scope % is left', target
      USING ERRCODE = 'check_violation', CONSTRAINT = TG_TABLE_NAME || '_in_live_scope';
  END IF;
  RETURN NEW;
END
$$;
CREATE TRIGGER scope_in_live_scope BEFORE INSERT ON scope
  FOR EACH ROW EXECUTE FUNCTION refuse_arm_outside_live_scope('enclosing_scope');
CREATE TRIGGER timer_in_live_scope BEFORE INSERT ON timer
  FOR EACH ROW EXECUTE FUNCTION refuse_arm_outside_live_scope('scope_id');
CREATE TRIGGER subscription_in_live_scope BEFORE INSERT ON subscription
  FOR EACH ROW EXECUTE FUNCTION refuse_arm_outside_live_scope('scope_id');

-- A scope is left once and never reopened, and its kind, place and
-- instance never change.
CREATE FUNCTION refuse_scope_reopen() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.left_at_seq IS NOT NULL AND NEW.left_at_seq IS DISTINCT FROM OLD.left_at_seq
    OR (NEW.instance_id, NEW.kind, NEW.path, NEW.execution, NEW.enclosing_scope)
      IS DISTINCT FROM (OLD.instance_id, OLD.kind, OLD.path, OLD.execution, OLD.enclosing_scope)
  THEN
    RAISE EXCEPTION 'scope % is left once and keeps its place', OLD.scope_id
      USING ERRCODE = 'check_violation', CONSTRAINT = 'scope_left_once';
  END IF;
  RETURN NEW;
END
$$;
CREATE TRIGGER scope_left_once BEFORE UPDATE ON scope
  FOR EACH ROW EXECUTE FUNCTION refuse_scope_reopen();

-- Checked at commit: a left scope holds no live scope and no armed timer
-- or subscription, and a claimed timer has fired.
CREATE FUNCTION refuse_outliving_arm() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_TABLE_NAME = 'timer' THEN
    IF EXISTS (
      SELECT 1 FROM timer WHERE timer_id = NEW.timer_id AND claimed_at IS NOT NULL AND fired_at IS NULL
    ) THEN
      RAISE EXCEPTION 'timer % is claimed and has not fired', NEW.timer_id
        USING ERRCODE = 'check_violation', CONSTRAINT = 'timer_claim_fires';
    END IF;
    RETURN NULL;
  END IF;
  IF EXISTS (
    SELECT 1 FROM scope s WHERE s.scope_id = NEW.scope_id AND s.left_at_seq IS NOT NULL AND (
      EXISTS (SELECT 1 FROM scope c WHERE c.enclosing_scope = s.scope_id AND c.left_at_seq IS NULL)
      OR EXISTS (
        SELECT 1 FROM timer t WHERE t.scope_id = s.scope_id
          AND t.fired_at IS NULL AND t.claimed_at IS NULL AND t.disarmed_at IS NULL
      )
      OR EXISTS (
        SELECT 1 FROM subscription b WHERE b.scope_id = s.scope_id AND b.disarmed_at IS NULL
      )
    )
  ) THEN
    RAISE EXCEPTION 'left scope % holds a live scope or an armed arm', NEW.scope_id
      USING ERRCODE = 'check_violation', CONSTRAINT = 'scope_outlived';
  END IF;
  RETURN NULL;
END
$$;
CREATE CONSTRAINT TRIGGER scope_outlived AFTER UPDATE OF left_at_seq ON scope
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW WHEN (NEW.left_at_seq IS NOT NULL) EXECUTE FUNCTION refuse_outliving_arm();
CREATE CONSTRAINT TRIGGER timer_claim_fires AFTER UPDATE OF claimed_at ON timer
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW WHEN (NEW.claimed_at IS NOT NULL) EXECUTE FUNCTION refuse_outliving_arm();

-- FerroTASK's own position on the CDR's change feed, per feed domain,
-- moved only after the events up to it are processed (section 9.3).
CREATE TABLE feed_position (
  feed_domain text PRIMARY KEY CHECK (feed_domain <> ''),
  processed_seq bigint NOT NULL CHECK (processed_seq >= 0),
  acknowledged_seq bigint CHECK (acknowledged_seq >= 0),
  CONSTRAINT feed_position_acknowledges_processed CHECK (acknowledged_seq <= processed_seq),
  moved_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

-- FerroTASK's own position on the AQL poll over commit_audit/time_committed:
-- the commit instant the next poll reads from, one row (section 9.3).
CREATE TABLE poll_position (
  only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
  since timestamptz NOT NULL,
  moved_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

-- The worklist index of section 7.7, keyed by plan instance and task
-- definition id and rebuilt from runtime state, each priority re-attached
-- from worklist_priority.
CREATE TABLE worklist_item (
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  task_definition_id text NOT NULL CHECK (task_definition_id <> ''),
  task_path text,
  decision_record text,
  CONSTRAINT worklist_item_names_its_work CHECK (task_path IS NOT NULL OR decision_record IS NOT NULL),
  performer_role text NOT NULL CHECK (performer_role <> ''),
  item_state text NOT NULL CHECK (item_state <> ''),
  PRIMARY KEY (instance_id, task_definition_id)
);

-- Append only; the current value is the latest row per item key (section
-- 10.1). A computed value, written by the application role under an A2b
-- grant, carries its priority; any other row is a control-plane change and
-- names its journal entry. A reset or a contest pins the item until a
-- clinician clears it (section 10.2).
CREATE TABLE worklist_priority (
  priority_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  task_definition_id text NOT NULL CHECK (task_definition_id <> ''),
  priority integer,
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  decision_record text NOT NULL CHECK (decision_record <> ''),
  computed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  pins boolean NOT NULL DEFAULT false,
  kind text NOT NULL DEFAULT 'value'
    CHECK (kind IN ('value', 'reset', 'contest', 'review', 'pin_clear')),
  journal_entry bytea CHECK (octet_length(journal_entry) = 32),
  CONSTRAINT worklist_priority_journalled CHECK ((kind = 'value') = (journal_entry IS NULL)),
  CONSTRAINT worklist_priority_value CHECK (kind <> 'value' OR priority IS NOT NULL)
);
CREATE INDEX worklist_priority_by_item ON worklist_priority (instance_id, task_definition_id, priority_id);

-- The PROPOSAL and HOLD records of the PROC 2.0.0 draft ("Engine moves,
-- confirmation and the never-list", "Interruption of underway work"), each
-- kept as its canonical JSON beside the columns the store reads. A target
-- has at most one pending proposal per move and a task at most one open
-- hold; a state leaves pending or open once.
CREATE TABLE proposal (
  proposal_id text PRIMARY KEY CHECK (proposal_id <> ''),
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  target text NOT NULL CHECK (target <> ''),
  move text NOT NULL CHECK (move <> ''),
  proposal_state text NOT NULL
    CHECK (proposal_state IN ('pending', 'confirmed', 'rejected', 'withdrawn')),
  record jsonb NOT NULL,
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0)
);
CREATE UNIQUE INDEX proposal_one_pending ON proposal (instance_id, target, move)
  WHERE proposal_state = 'pending';

CREATE TABLE hold (
  hold_id text PRIMARY KEY CHECK (hold_id <> ''),
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  task_execution text NOT NULL CHECK (task_execution <> ''),
  hold_state text NOT NULL CHECK (hold_state IN ('open', 'acknowledged', 'expired', 'released')),
  hold_until timestamptz,
  record jsonb NOT NULL,
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0)
);
CREATE UNIQUE INDEX hold_one_open ON hold (instance_id, task_execution) WHERE hold_state = 'open';
CREATE INDEX hold_due ON hold (hold_until, hold_id) WHERE hold_state = 'open' AND hold_until IS NOT NULL;

CREATE FUNCTION refuse_proposal_reopen() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.proposal_state <> 'pending'
    OR (NEW.instance_id, NEW.target, NEW.move) IS DISTINCT FROM (OLD.instance_id, OLD.target, OLD.move)
  THEN
    RAISE EXCEPTION 'proposal % is decided once and keeps its move', OLD.proposal_id
      USING ERRCODE = 'check_violation', CONSTRAINT = 'proposal_decided_once';
  END IF;
  RETURN NEW;
END
$$;
CREATE TRIGGER proposal_decided_once BEFORE UPDATE ON proposal
  FOR EACH ROW EXECUTE FUNCTION refuse_proposal_reopen();

CREATE FUNCTION refuse_hold_reopen() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.hold_state <> 'open'
    OR (NEW.instance_id, NEW.task_execution, NEW.hold_until)
      IS DISTINCT FROM (OLD.instance_id, OLD.task_execution, OLD.hold_until)
  THEN
    RAISE EXCEPTION 'hold % ends once and keeps its task', OLD.hold_id
      USING ERRCODE = 'check_violation', CONSTRAINT = 'hold_ended_once';
  END IF;
  RETURN NEW;
END
$$;
CREATE TRIGGER hold_ended_once BEFORE UPDATE ON hold
  FOR EACH ROW EXECUTE FUNCTION refuse_hold_reopen();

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
    'task_state', 'scope', 'timer', 'commit_point', 'subscription', 'worklist_item', 'worklist_priority',
    'proposal', 'hold'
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
