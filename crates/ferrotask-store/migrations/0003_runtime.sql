-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The per-EHR keys, the current lookup key and the runtime state of plan
-- instances (docs/architecture.md sections 7.7, 8.1, 8.3, 8.5, 9.3, 9.4,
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

-- Changed only through the transition table (section 7.3).
CREATE TABLE task_state (
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  task_path text NOT NULL CHECK (task_path <> ''),
  lifecycle_state text NOT NULL CHECK (lifecycle_state <> ''),
  claim text,
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0),
  PRIMARY KEY (instance_id, task_path)
);

-- Section 8.3: the due instant is stored once, and the effect and fired_at
-- are written in the claiming transaction.
CREATE TABLE timer (
  timer_id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  kind text NOT NULL CHECK (kind <> ''),
  due_at timestamptz NOT NULL,
  idempotency_key text NOT NULL UNIQUE CHECK (idempotency_key <> ''),
  claimed_by text,
  claimed_at timestamptz,
  fired_at timestamptz,
  firing jsonb,
  CONSTRAINT timer_fired_with_record CHECK ((fired_at IS NULL) = (firing IS NULL))
);
CREATE INDEX timer_due ON timer (due_at) WHERE fired_at IS NULL;
CREATE INDEX timer_by_instance ON timer (instance_id);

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
-- re-evaluates, moved by the scheduler.
CREATE TABLE subscription (
  subscription_id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES plan_instance (instance_id),
  watermark text,
  expressions jsonb NOT NULL,
  moved_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX subscription_by_instance ON subscription (instance_id);

-- FerroTASK's own position on the CDR's change feed, per feed domain,
-- moved only after the events up to it are processed (section 9.3).
CREATE TABLE feed_position (
  feed_domain text PRIMARY KEY CHECK (feed_domain <> ''),
  processed_seq bigint NOT NULL CHECK (processed_seq >= 0),
  acknowledged_seq bigint CHECK (acknowledged_seq >= 0),
  CONSTRAINT feed_position_acknowledges_processed CHECK (acknowledged_seq <= processed_seq),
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
