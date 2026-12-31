-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The per-EHR keys, the current lookup key and the runtime state of work
-- plan executions (docs/architecture.md sections 7.3, 7.7, 8.1, 8.3, 8.5, 9.3, 9.4,
-- 10.1 and 25.9).
--
-- Every column that resolves to the subject is sealed: AES-256-GCM under the
-- EHR's key from subject_key, stored as the 12-byte nonce, the ciphertext
-- and the 16-byte tag in one value, so a sealed value is longer than 28
-- bytes. The operational tables reach the EHR only through the execution
-- records, whose key_id names the key. Every HMAC digest, sealed value and wrapped
-- key names its algorithm, and a check admits only the ids this build
-- knows (section 26). Row-level policies limit the privacy role's deletes
-- to the executions of the subject being erased. No specification governs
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
  CONSTRAINT subject_key_wrap_algorithm CHECK (wrap_algorithm IN ('aes-256-kwp')),
  seal_algorithm text NOT NULL,
  CONSTRAINT subject_key_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm'))
);

-- A party-keyed subject (a focus that resolved to no EHR) linked to the
-- EHR's subject it later resolved to, so erasing the EHR's subject erases
-- the party's key with it (section 8.5).
CREATE TABLE subject_key_link (
  party_key_id uuid NOT NULL REFERENCES subject_key (key_id) ON DELETE CASCADE,
  ehr_key_id uuid NOT NULL REFERENCES subject_key (key_id) ON DELETE CASCADE,
  PRIMARY KEY (party_key_id, ehr_key_id)
);

-- One row: the id of the current lookup key, changed only by
-- `keys rotate-lookup` under the journal lock (section 25.9). It is unset
-- until the server records the first lookup key it is configured with.
CREATE TABLE lookup_key (
  only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
  lookup_key_id text CHECK (lookup_key_id <> '')
);
INSERT INTO lookup_key (lookup_key_id) VALUES (NULL);

-- The execution records of the PROC 2.0.0 draft ("Execution records"),
-- flat and naming one another by uid, none holding definition content
-- (rule E1). A record that names a patient (an individual execution, an
-- item execution with a focus, an EHR or entries) is kept whole as its
-- canonical JSON sealed under that patient's key; any other is kept in the
-- clear. Beside it sit the columns the store reads, which a write keeps
-- equal to the record. key_id carries no foreign key: an erasure destroys
-- the key row, and the record stays sealed under a key that resolves to
-- nothing. The trigger hold_subject_key refuses a new record under such a
-- key. WORK_PLAN_EXECUTION.history_head is read from history_segment.
CREATE TABLE work_plan_execution (
  execution_id uuid PRIMARY KEY,
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  subject_kind text NOT NULL CHECK (subject_kind IN ('individual', 'group')),
  status text NOT NULL CHECK (
    status IN (
      'planned', 'active', 'suspended', 'completed', 'cancelled', 'abandoned', 'failed',
      'entered_in_error'
    )
  ),
  replaces uuid REFERENCES work_plan_execution (execution_id),
  replaced_by uuid REFERENCES work_plan_execution (execution_id),
  -- The deployment version the execution was created through, and the data
  -- category of that deployment, which every event of its history is
  -- retained as (the governance profile, "Deployments").
  deployment_id uuid NOT NULL,
  deployment_version integer NOT NULL,
  CONSTRAINT work_plan_execution_deployment FOREIGN KEY (deployment_id, deployment_version)
    REFERENCES deployment (deployment_id, version),
  data_category text NOT NULL CHECK (data_category <> ''),
  -- The DEFINITION_ID the execution runs, which a worklist filter names.
  definition_id text,
  -- The index of the party its subject refers to, which a worklist filter
  -- names: an HMAC under a key derived from the subject key of a sealed
  -- record, so an erasure leaves it matching nothing, and a SHA-256 of a
  -- clear one (ferrotask_store::worklist).
  subject_index bytea CHECK (octet_length(subject_index) = 32),
  subject_index_algorithm text,
  CONSTRAINT work_plan_execution_subject_index_algorithm
    CHECK (subject_index_algorithm IN ('hmac-sha-256', 'sha-256')),
  CONSTRAINT work_plan_execution_subject_index_names_algorithm
    CHECK ((subject_index IS NULL) = (subject_index_algorithm IS NULL)),
  key_id uuid,
  record json CHECK (json_typeof(record) = 'object'),
  record_sealed bytea CHECK (octet_length(record_sealed) > 28),
  seal_algorithm text,
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0),
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  -- When the store recorded the status becoming terminal, by the database
  -- clock, which the operator's count of executions ended since an instant
  -- reads; set by work_plan_execution_records_end.
  ended_at timestamptz,
  CONSTRAINT work_plan_execution_ended_when_terminal CHECK (
    (ended_at IS NOT NULL) = (status IN ('completed', 'cancelled', 'abandoned', 'failed', 'entered_in_error'))
  ),
  CONSTRAINT work_plan_execution_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm')),
  CONSTRAINT work_plan_execution_one_record CHECK ((record IS NULL) <> (record_sealed IS NULL)),
  CONSTRAINT work_plan_execution_sealed_under_key CHECK (
    (record_sealed IS NULL) = (key_id IS NULL) AND (record_sealed IS NULL) = (seal_algorithm IS NULL)
  ),
  CONSTRAINT work_plan_execution_ehr_for_individual CHECK (
    (subject_kind = 'individual') = (key_id IS NOT NULL)
  ),
  CONSTRAINT work_plan_execution_replacement_link CHECK (replaced_by IS NULL OR status = 'abandoned')
);
CREATE INDEX work_plan_execution_by_key ON work_plan_execution (key_id);
CREATE INDEX work_plan_execution_by_artefact ON work_plan_execution (artefact_hash);
-- The artefacts still run, whose templates the service identity's token asks
-- read on (ferrotask_store::poll::read_templates).
CREATE INDEX work_plan_execution_running ON work_plan_execution (artefact_hash) WHERE ended_at IS NULL;
-- The execution listing's two orders, which a page walks from the place it
-- continues after (ferrotask_store::execution::listing::listed).
CREATE INDEX work_plan_execution_listing ON work_plan_execution (created_at, execution_id);
CREATE INDEX work_plan_execution_by_status ON work_plan_execution (status, created_at, execution_id);
-- The executions ended since an instant, which the operator counts.
CREATE INDEX work_plan_execution_ended ON work_plan_execution (ended_at) WHERE ended_at IS NOT NULL;

-- A status that becomes terminal records when; a terminal status that
-- moves to another terminal one keeps the first end. No specification
-- governs this: our own design.
CREATE FUNCTION record_execution_end() RETURNS trigger
LANGUAGE plpgsql AS $ended$
BEGIN
  IF NEW.status IN ('completed', 'cancelled', 'abandoned', 'failed', 'entered_in_error') THEN
    NEW.ended_at := CASE WHEN TG_OP = 'UPDATE' THEN coalesce(OLD.ended_at, clock_timestamp())
      ELSE clock_timestamp() END;
  ELSE
    NEW.ended_at := NULL;
  END IF;
  RETURN NEW;
END
$ended$;

CREATE TRIGGER work_plan_execution_records_end BEFORE INSERT OR UPDATE ON work_plan_execution
  FOR EACH ROW EXECUTE FUNCTION record_execution_end();

-- An execution keeps the definition version it was created for, its
-- subject and its key for its whole life (PROC 2.0.0 draft, "Running
-- executions and new definition versions"): a new version applies to new
-- executions only.
CREATE FUNCTION refuse_definition_change() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
BEGIN
  IF (NEW.artefact_hash, NEW.subject_kind, NEW.key_id, NEW.replaces, NEW.definition_id,
      NEW.subject_index)
    IS DISTINCT FROM (OLD.artefact_hash, OLD.subject_kind, OLD.key_id, OLD.replaces,
      OLD.definition_id, OLD.subject_index)
  THEN
    RAISE EXCEPTION 'an execution keeps its definition and its subject'
      USING ERRCODE = 'check_violation', CONSTRAINT = 'work_plan_execution_keeps_definition';
  END IF;
  RETURN NEW;
END
$refuse$;

CREATE TRIGGER work_plan_execution_keeps_definition BEFORE UPDATE ON work_plan_execution
  FOR EACH ROW EXECUTE FUNCTION refuse_definition_change();

-- TASK_PLAN_EXECUTION: one per execution of a task plan, never sealed (it
-- names no patient). started_by names the sub-plan or hand-off task
-- execution that started it.
CREATE TABLE task_plan_execution (
  plan_execution_id uuid PRIMARY KEY,
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  plan_id text NOT NULL CHECK (plan_id <> ''),
  execution_number integer NOT NULL CHECK (execution_number > 0),
  started_by uuid,
  status text NOT NULL CHECK (
    status IN (
      'planned', 'active', 'suspended', 'completed', 'cancelled', 'abandoned', 'failed',
      'entered_in_error'
    )
  ),
  record json NOT NULL CHECK (json_typeof(record) = 'object'),
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0),
  UNIQUE (plan_execution_id, execution_id),
  UNIQUE (execution_id, plan_id, execution_number)
);

-- GROUP_EXECUTION and TASK_EXECUTION, created only when execution reaches
-- their item (rule E2) and changed only through the transition table, the
-- aggregate state and the allocation operations (section 7.3). Each sits
-- in one task plan execution of its work plan execution, under a parent
-- group execution and a retried execution of that same plan execution.
CREATE TABLE item_execution (
  item_execution_id uuid PRIMARY KEY,
  execution_id uuid NOT NULL,
  plan_execution_id uuid NOT NULL,
  is_group boolean NOT NULL,
  item_id text NOT NULL CHECK (item_id <> ''),
  execution_number integer NOT NULL CHECK (execution_number > 0),
  parent uuid,
  retry_of uuid,
  state text NOT NULL CHECK (
    state IN (
      'planned', 'available', 'underway', 'suspended', 'completed', 'cancelled', 'abandoned',
      'failed', 'entered_in_error'
    )
  ),
  key_id uuid,
  record json CHECK (json_typeof(record) = 'object'),
  record_sealed bytea CHECK (octet_length(record_sealed) > 28),
  seal_algorithm text,
  -- The columns query_worklist filters, orders and pages a task execution
  -- by, which a write keeps equal to the record (docs/architecture.md
  -- section 7.7). owner_index and owner_ref_index index its owner and the
  -- party the owner refers to, focus_index the party its focus names: the
  -- owner under the deployment's worklist index key, the focus under a key
  -- derived from the subject key, each a SHA-256 for a clear record, and
  -- index_algorithm names which. priority_code is its priority's
  -- terminology and code, priority_rank the draft's order of it (none for
  -- a code outside the draft's four), and the
  -- second and nanosecond columns its due and available instants, with
  -- due_unread and available_unread set for a time that is no instant.
  owner_index bytea CHECK (octet_length(owner_index) = 32),
  owner_ref_index bytea CHECK (octet_length(owner_ref_index) = 32),
  focus_index bytea CHECK (octet_length(focus_index) = 32),
  index_algorithm text,
  priority_code text,
  priority_rank smallint CHECK (priority_rank >= 0),
  due_second bigint,
  due_nanosecond integer,
  due_unread boolean NOT NULL DEFAULT false,
  available_second bigint,
  available_nanosecond integer,
  available_unread boolean NOT NULL DEFAULT false,
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0),
  UNIQUE (item_execution_id, plan_execution_id),
  UNIQUE (plan_execution_id, item_id, execution_number),
  CONSTRAINT item_execution_in_its_plan FOREIGN KEY (plan_execution_id, execution_id)
    REFERENCES task_plan_execution (plan_execution_id, execution_id),
  CONSTRAINT item_execution_parent_in_its_plan FOREIGN KEY (parent, plan_execution_id)
    REFERENCES item_execution (item_execution_id, plan_execution_id),
  CONSTRAINT item_execution_retries_in_its_plan FOREIGN KEY (retry_of, plan_execution_id)
    REFERENCES item_execution (item_execution_id, plan_execution_id),
  CONSTRAINT item_execution_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm')),
  CONSTRAINT item_execution_one_record CHECK ((record IS NULL) <> (record_sealed IS NULL)),
  CONSTRAINT item_execution_sealed_under_key CHECK (
    (record_sealed IS NULL) = (key_id IS NULL) AND (record_sealed IS NULL) = (seal_algorithm IS NULL)
  ),
  CONSTRAINT item_execution_index_algorithm CHECK (index_algorithm IN ('hmac-sha-256', 'sha-256')),
  CONSTRAINT item_execution_index_names_algorithm CHECK (
    (owner_index IS NULL AND owner_ref_index IS NULL AND focus_index IS NULL)
      = (index_algorithm IS NULL)
  ),
  CONSTRAINT item_execution_due_instant CHECK (
    (due_second IS NULL) = (due_nanosecond IS NULL) AND NOT (due_unread AND due_second IS NOT NULL)
  ),
  CONSTRAINT item_execution_available_instant CHECK (
    (available_second IS NULL) = (available_nanosecond IS NULL)
      AND NOT (available_unread AND available_second IS NOT NULL)
  )
);
CREATE INDEX item_execution_by_execution ON item_execution (execution_id);
-- The failed items and the retries that answer them, which the operator's
-- needs-attention filter reads (ferrotask_store::execution::listing).
CREATE INDEX item_execution_failed ON item_execution (execution_id) WHERE state = 'failed';
CREATE INDEX item_execution_by_retried ON item_execution (retry_of) WHERE retry_of IS NOT NULL;
-- The task executions query_worklist reads, by state.
CREATE INDEX item_execution_tasks_by_state ON item_execution (state, execution_id)
  WHERE NOT is_group;
-- The task executions in the order query_worklist offers them (PROC 2.0.0
-- draft, "Worklist operations": priority, due time, available time, uid),
-- which a page walks from its continuation's place and leaves at its last
-- task. Each NULLS LAST column folds NULL into a value past every value it
-- holds, so one row-value comparison walks the index; a uuid orders as its
-- text does in the "C" collation.
CREATE INDEX item_execution_worklist_order ON item_execution (
  (coalesce(priority_rank::integer, 2147483647)),
  (coalesce(due_second, 9223372036854775807)), (coalesce(due_nanosecond, 0)),
  (coalesce(available_second, 9223372036854775807)), (coalesce(available_nanosecond, 0)),
  item_execution_id
) WHERE NOT is_group;
-- The task executions with a time that is no instant, which refuse a
-- worklist query that selects them (rule W1).
CREATE INDEX item_execution_unread ON item_execution (item_execution_id)
  WHERE NOT is_group AND (due_unread OR available_unread);

-- An item execution keeps its place: its plan execution, item, number,
-- parent and the execution it retries. A terminal one never changes state
-- (rule E5) except by mark_in_error ("Transitions").
CREATE FUNCTION refuse_item_move() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF (NEW.execution_id, NEW.plan_execution_id, NEW.is_group, NEW.item_id, NEW.execution_number,
      NEW.parent, NEW.retry_of)
    IS DISTINCT FROM (OLD.execution_id, OLD.plan_execution_id, OLD.is_group, OLD.item_id,
      OLD.execution_number, OLD.parent, OLD.retry_of)
    OR OLD.state IN ('completed', 'cancelled', 'abandoned', 'failed', 'entered_in_error')
      AND NEW.state IS DISTINCT FROM OLD.state
      AND (OLD.state = 'entered_in_error' OR NEW.state <> 'entered_in_error')
  THEN
    RAISE EXCEPTION 'item execution % keeps its place and its terminal state', OLD.item_execution_id
      USING ERRCODE = 'check_violation', CONSTRAINT = 'item_execution_keeps_place';
  END IF;
  RETURN NEW;
END
$$;
CREATE TRIGGER item_execution_keeps_place BEFORE UPDATE ON item_execution
  FOR EACH ROW EXECUTE FUNCTION refuse_item_move();

-- CONTEXT_VALUE: the current value of one context variable in one
-- execution, for the whole execution or for one item execution ("Execution
-- records"). It is runtime state and leaves no copy in the history (the
-- draft's rule 4). A value of an individual's execution is sealed under the
-- subject's key, as a clinical value may be. A value that is a
-- HIER_OBJECT_ID naming a UUID keeps that UUID in names_uid, in the clear,
-- so the retention purge sees which results a running execution holds.
CREATE TABLE context_value (
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  variable text NOT NULL CHECK (variable <> ''),
  scope uuid REFERENCES item_execution (item_execution_id),
  value_state text NOT NULL CHECK (value_state IN ('present', 'absent', 'unknown')),
  key_id uuid,
  record json CHECK (json_typeof(record) = 'object'),
  record_sealed bytea CHECK (octet_length(record_sealed) > 28),
  seal_algorithm text,
  names_uid uuid,
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0),
  UNIQUE NULLS NOT DISTINCT (execution_id, variable, scope),
  CONSTRAINT context_value_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm')),
  CONSTRAINT context_value_one_record CHECK ((record IS NULL) <> (record_sealed IS NULL)),
  CONSTRAINT context_value_sealed_under_key CHECK (
    (record_sealed IS NULL) = (key_id IS NULL) AND (record_sealed IS NULL) = (seal_algorithm IS NULL)
  ),
  CONSTRAINT context_value_names_only_when_present CHECK (names_uid IS NULL OR value_state = 'present')
);
CREATE INDEX context_value_by_named_uid ON context_value (names_uid) WHERE names_uid IS NOT NULL;

-- Whether a running execution holds `uid`: a context value of a work plan
-- execution in no terminal status names it. An engine keeps a result at
-- least as long as a task plan that holds its uid runs (CDS 3.0.0 draft,
-- "The evaluation service"). It runs as its owner, the schema owner, with
-- its search path pinned, the temporary schema last and every table named
-- with its schema, so the signer and the retention role test it
-- without reading context values; it answers that boolean and nothing
-- else.
CREATE FUNCTION result_held(uid uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp
RETURN EXISTS (
  SELECT 1 FROM public.context_value v
  JOIN public.work_plan_execution e ON e.execution_id = v.execution_id
  WHERE v.names_uid = result_held.uid
    AND e.status IN ('planned', 'active', 'suspended')
);

-- Section 7.5: the scopes of a work plan execution, one per work plan, task
-- plan or item execution record, named by the record's uid, and one per
-- branch of a choice group's record. A scope is opened live inside a live
-- enclosing scope of the same execution and left once, with the history
-- sequence of the transaction that left it; a retry's new record opens a new
-- scope. Only the work plan's scope has no enclosing scope.
CREATE TABLE scope (
  scope_id uuid PRIMARY KEY,
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  kind text NOT NULL CHECK (
    kind IN ('task_execution', 'branch', 'group', 'task_plan', 'work_plan')
  ),
  record_uid uuid NOT NULL,
  branch text CHECK (branch <> ''),
  enclosing_scope uuid,
  decided_branch text CHECK (decided_branch <> ''),
  left_at_seq bigint CHECK (left_at_seq >= 0),
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0),
  opened_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  UNIQUE (scope_id, execution_id),
  UNIQUE NULLS NOT DISTINCT (execution_id, record_uid, branch),
  CONSTRAINT scope_branch_only_of_a_branch CHECK ((kind = 'branch') = (branch IS NOT NULL)),
  CONSTRAINT scope_encloses_within_its_execution FOREIGN KEY (enclosing_scope, execution_id)
    REFERENCES scope (scope_id, execution_id),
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
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  scope_id uuid NOT NULL,
  kind text NOT NULL CHECK (kind <> ''),
  due_at timestamptz NOT NULL,
  zone text CHECK (zone <> ''),
  local_time timestamp,
  recurrence text CHECK (recurrence <> ''),
  idempotency_key text NOT NULL CHECK (idempotency_key <> ''),
  claimed_by text CHECK (claimed_by <> ''),
  claimed_at timestamptz,
  fired_at timestamptz,
  firing jsonb,
  disarmed_at timestamptz,
  CONSTRAINT timer_armed_in_its_execution FOREIGN KEY (scope_id, execution_id)
    REFERENCES scope (scope_id, execution_id),
  CONSTRAINT timer_local_rule_whole CHECK ((zone IS NULL) = (local_time IS NULL)),
  CONSTRAINT timer_recurs_by_local_rule CHECK (recurrence IS NULL OR local_time IS NOT NULL),
  CONSTRAINT timer_claimed_by_someone CHECK ((claimed_by IS NULL) = (claimed_at IS NULL)),
  CONSTRAINT timer_fired_with_record CHECK ((fired_at IS NULL) = (firing IS NULL)),
  CONSTRAINT timer_fired_when_claimed CHECK (fired_at IS NULL OR claimed_at IS NOT NULL),
  CONSTRAINT timer_disarmed_unclaimed CHECK (disarmed_at IS NULL OR claimed_at IS NULL)
);
CREATE INDEX timer_due ON timer (due_at, timer_id)
  WHERE fired_at IS NULL AND claimed_at IS NULL AND disarmed_at IS NULL;
CREATE INDEX timer_by_execution ON timer (execution_id);
-- One live timer per idempotency key: a timer disarmed by a recovery's
-- rearm frees its key for the timer armed in its place.
CREATE UNIQUE INDEX timer_one_per_key ON timer (idempotency_key) WHERE disarmed_at IS NULL;
CREATE INDEX timer_armed_by_scope ON timer (scope_id)
  WHERE fired_at IS NULL AND claimed_at IS NULL AND disarmed_at IS NULL;

-- Engine commits alone (section 9.4), one row per commit key. The intent
-- is written before any CDR call: the EHR it goes to and the composition,
-- each sealed under the EHR's key from subject_key, which key_id names, and
-- the template it is built from, whose create scope its commit asks for. A
-- committed point names the version the CDR holds under the key. A failed
-- attempt keeps the CDR status, the typed refusal class and the request id,
-- never the CDR's error body, and the instant of the next attempt; a point
-- whose budget runs out is in commit pending and is never dropped (section
-- 25.8). A halt of the artefact that generated the point holds it, and an
-- operator's release or discard after the lift names who decided, why, and
-- the decision's journal entry (section 25.10). A release also keeps its
-- instant, except one replayed after a restore: a release made before the
-- newest restore proves nothing about the window that restore lost.
CREATE TABLE commit_point (
  commit_id uuid PRIMARY KEY,
  execution_id uuid REFERENCES work_plan_execution (execution_id),
  decision_uid uuid,
  act_sealed bytea CHECK (octet_length(act_sealed) > 28),
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  commit_key text NOT NULL UNIQUE CHECK (commit_key <> ''),
  template_id text NOT NULL CHECK (template_id <> ''),
  key_id uuid NOT NULL REFERENCES subject_key (key_id),
  ehr_id_sealed bytea NOT NULL CHECK (octet_length(ehr_id_sealed) > 28),
  composition_sealed bytea NOT NULL CHECK (octet_length(composition_sealed) > 28),
  description text CHECK (description <> ''),
  commit_state text NOT NULL CHECK (
    commit_state IN ('intent', 'committed', 'commit pending', 'held', 'discarded')
  ),
  composition_uid_sealed bytea CHECK (octet_length(composition_uid_sealed) > 28),
  attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  next_attempt_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  cdr_status smallint CHECK (cdr_status BETWEEN 100 AND 599),
  refusal_class text CHECK (refusal_class <> ''),
  request_id text CHECK (request_id <> ''),
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  seal_algorithm text NOT NULL,
  decided_by text CHECK (decided_by <> ''),
  decision_reason text CHECK (decision_reason <> ''),
  decision_entry bytea CHECK (octet_length(decision_entry) = 32),
  released_at timestamptz,
  caused_at timestamptz,
  claimed_by text CHECK (claimed_by <> ''),
  claimed_until timestamptz,
  CONSTRAINT commit_point_lease_whole CHECK ((claimed_by IS NULL) = (claimed_until IS NULL)),
  CONSTRAINT commit_point_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm')),
  CONSTRAINT commit_point_committed_names_its_version CHECK (
    (commit_state = 'committed') = (composition_uid_sealed IS NOT NULL)
  ),
  CONSTRAINT commit_point_decision_whole CHECK (
    (decided_by IS NULL) = (decision_reason IS NULL)
    AND (decided_by IS NULL) = (decision_entry IS NULL)
  ),
  CONSTRAINT commit_point_released_decided CHECK (released_at IS NULL OR decided_by IS NOT NULL),
  CONSTRAINT commit_point_discard_decided CHECK (
    commit_state <> 'discarded' OR decided_by IS NOT NULL
  ),
  CONSTRAINT commit_point_one_owner CHECK ((execution_id IS NULL) <> (decision_uid IS NULL)),
  CONSTRAINT commit_point_decision_names_its_act CHECK ((decision_uid IS NULL) = (act_sealed IS NULL)),
  CONSTRAINT commit_point_caused_decision CHECK (caused_at IS NULL OR decision_uid IS NOT NULL)
);
CREATE INDEX commit_point_by_execution ON commit_point (execution_id);
-- The unattended scores of a subject, newest first (ferrotask_store::commit::score).
CREATE INDEX commit_point_scores ON commit_point (key_id, created_at DESC)
  WHERE decision_uid IS NOT NULL;
CREATE INDEX commit_point_by_artefact ON commit_point (artefact_hash)
  WHERE commit_state IN ('intent', 'commit pending');
CREATE INDEX commit_point_waiting ON commit_point (next_attempt_at, commit_id)
  WHERE commit_state IN ('intent', 'commit pending');
-- The executions with a point held or in commit pending, which the
-- operator's needs-attention filter reads.
CREATE INDEX commit_point_attention ON commit_point (execution_id)
  WHERE commit_state IN ('held', 'commit pending');
-- The points committed per day, which the operator counts (ferrotask_store::daily).
CREATE INDEX commit_point_committed ON commit_point (updated_at) WHERE commit_state = 'committed';

-- The AQL poll watermarks of an execution and the expressions each change
-- re-evaluates, moved by the scheduler, each armed in a live scope and
-- disarmed with it (section 8.3).
CREATE TABLE subscription (
  subscription_id uuid PRIMARY KEY,
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  scope_id uuid NOT NULL,
  watermark text,
  expressions jsonb NOT NULL,
  moved_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  disarmed_at timestamptz,
  CONSTRAINT subscription_armed_in_its_execution FOREIGN KEY (scope_id, execution_id)
    REFERENCES scope (scope_id, execution_id)
);
CREATE INDEX subscription_by_execution ON subscription (execution_id);
CREATE INDEX subscription_armed_by_scope ON subscription (scope_id) WHERE disarmed_at IS NULL;

-- What has occurred in a live scope since its record was reached, which a
-- later timer or move reads (PROC 2.0.0 draft, "Timing and events"): an
-- event of its start (start/<n>), an exit that fired while work in the
-- scope was still open (exit/<n>), a before_* relative timing that was
-- checked once (related/<n>), and, in the scope of a sequential repeat's
-- most recent iteration, its until event that is no timer event (until)
-- and a next iteration its unknown until_condition defers (deferred); and
-- for a state trigger among the start or exit events, that it was
-- evaluated since arming (trigger/...) and that its condition was True
-- when last evaluated (trigger-true/...).
CREATE TABLE occurrence (
  scope_id uuid NOT NULL,
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  mark text NOT NULL CHECK (
    mark ~ '^((start|exit|related)/(0|[1-9][0-9]*)|(trigger|trigger-true)/(start|exit)/(0|[1-9][0-9]*)|until|deferred)$'
  ),
  occurred_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  PRIMARY KEY (scope_id, mark),
  CONSTRAINT occurrence_in_its_execution FOREIGN KEY (scope_id, execution_id)
    REFERENCES scope (scope_id, execution_id)
);
CREATE INDEX occurrence_by_execution ON occurrence (execution_id);

-- The task executions a suspend_execution suspended, which its
-- resume_execution resumes when they are still suspended (PROC 2.0.0
-- draft, "Aggregate state", Suspending an execution). Rows live only while
-- the execution is suspended.
CREATE TABLE suspension (
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  item_execution_id uuid NOT NULL REFERENCES item_execution (item_execution_id),
  PRIMARY KEY (execution_id, item_execution_id)
);

-- Section 9.3: the watch index of the PROC 2.0.0 draft ("Data requirements
-- and change detection"), one row per requirement of an on_change external
-- variable: the subject_key id of the EHR it is read against, the
-- archetype id and optional template id a change is matched on, and the
-- variable read again. A watch is armed in a live scope and disarmed with
-- it, so the live watches stay bounded by the open items. stale_at is the
-- instant the newest matching entry the last read found passes the
-- requirement's currency, when the variable is read again.
CREATE TABLE watch (
  watch_id uuid PRIMARY KEY,
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  scope_id uuid NOT NULL,
  key_id uuid NOT NULL REFERENCES subject_key (key_id),
  archetype_id text NOT NULL CHECK (archetype_id <> ''),
  template_id text CHECK (template_id <> ''),
  variable text NOT NULL CHECK (variable <> ''),
  stale_at timestamptz,
  armed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  disarmed_at timestamptz,
  CONSTRAINT watch_armed_in_its_execution FOREIGN KEY (scope_id, execution_id)
    REFERENCES scope (scope_id, execution_id)
);
CREATE INDEX watch_live_by_subject ON watch (key_id, archetype_id) WHERE disarmed_at IS NULL;
CREATE INDEX watch_armed_by_scope ON watch (scope_id) WHERE disarmed_at IS NULL;
CREATE INDEX watch_by_execution ON watch (execution_id);
CREATE INDEX watch_stale ON watch (execution_id, stale_at) WHERE disarmed_at IS NULL AND stale_at IS NOT NULL;

-- A change a live watch matched: the variable is read again for that
-- contribution, recorded once however often the feed delivers it.
CREATE TABLE watch_reread (
  watch_id uuid NOT NULL REFERENCES watch (watch_id),
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  contribution text NOT NULL CHECK (contribution <> ''),
  committed_at timestamptz,
  noted_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  PRIMARY KEY (watch_id, contribution)
);
CREATE INDEX watch_reread_by_execution ON watch_reread (execution_id, noted_at);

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
CREATE TRIGGER watch_in_live_scope BEFORE INSERT ON watch
  FOR EACH ROW EXECUTE FUNCTION refuse_arm_outside_live_scope('scope_id');

-- A scope is left once and never reopened, and its kind, its record and
-- its place never change.
CREATE FUNCTION refuse_scope_reopen() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.left_at_seq IS NOT NULL AND NEW.left_at_seq IS DISTINCT FROM OLD.left_at_seq
    OR (NEW.execution_id, NEW.kind, NEW.record_uid, NEW.branch, NEW.enclosing_scope)
      IS DISTINCT FROM (OLD.execution_id, OLD.kind, OLD.record_uid, OLD.branch, OLD.enclosing_scope)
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
-- subscription or watch, and a claimed timer has fired.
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
      OR EXISTS (
        SELECT 1 FROM watch w WHERE w.scope_id = s.scope_id AND w.disarmed_at IS NULL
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
-- moved only after the events up to it are processed (section 9.3); empty
-- before the first processed page. In safe mode the reader moves no
-- position: it scans for `erase` events up to scanned_seq. After a
-- restore it acknowledges nothing below ack_floor, the first seq a read
-- after the CDR's cursor served, and floor_pending holds while that read
-- has served nothing yet (sections 9.3 and 25.1).
CREATE TABLE feed_position (
  feed_domain text PRIMARY KEY CHECK (feed_domain <> ''),
  processed_seq bigint CHECK (processed_seq >= 0),
  acknowledged_seq bigint CHECK (acknowledged_seq >= 0),
  CONSTRAINT feed_position_acknowledges_processed CHECK (acknowledged_seq <= processed_seq),
  scanned_seq bigint CHECK (scanned_seq >= 0),
  ack_floor bigint CHECK (ack_floor > 0),
  floor_pending boolean NOT NULL DEFAULT false,
  CONSTRAINT feed_position_floor_once CHECK (NOT (floor_pending AND ack_floor IS NOT NULL)),
  moved_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

-- FerroTASK's own position on the AQL poll over commit_audit/time_committed:
-- the commit instant the next poll reads from, one row (section 9.3).
CREATE TABLE poll_position (
  only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
  since timestamptz NOT NULL,
  moved_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  -- The restore epoch whose restore point the position was rewound to
  -- after a restore on a CDR without a positioned feed (section 25.1), so
  -- each restore rewinds it once.
  rewound_epoch bigint
);

-- The worklist index of section 7.7: one row per open task execution or
-- pending proposal, rebuilt from runtime state.
CREATE TABLE worklist_item (
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  item_uid uuid PRIMARY KEY,
  item_kind text NOT NULL CHECK (item_kind IN ('task', 'proposal')),
  performer_role text NOT NULL CHECK (performer_role <> ''),
  item_state text NOT NULL CHECK (item_state <> '')
);

-- The decision record each UNATTENDED_ACT_RECORD joins, by the act's uid
-- (CDS 3.0.0 draft master10), so an act is found by its uid alone; insert
-- only. The act itself is sealed on the decision record's chain.
CREATE TABLE unattended_act (
  act_uid uuid PRIMARY KEY,
  decision_record uuid NOT NULL
);

-- A data subject's contest of one A2b output of one decision record under
-- GDPR Art 22(3) (section 10.2), recorded by the controller's staff; insert
-- only, with its journal entry. The statement joins the decision record as
-- a history row sealed under the EHR's key, so no column here holds it.
CREATE TABLE contest (
  contest_id uuid PRIMARY KEY,
  decision_record uuid NOT NULL,
  output text NOT NULL CHECK (output = 'score'),
  recorded_by text NOT NULL CHECK (recorded_by <> ''),
  contested_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32),
  CONSTRAINT contest_once UNIQUE (decision_record, output)
);

-- The reviewing role's outcome on one contest, at most one; insert only,
-- with its journal entry. A contested score is upheld or superseded by the
-- entry the reviewer committed. The reason joins the decision record, sealed like the
-- statement.
CREATE TABLE contest_outcome (
  contest_id uuid PRIMARY KEY REFERENCES contest (contest_id),
  outcome text NOT NULL CHECK (outcome IN ('upheld', 'superseded')),
  superseding_entry text CHECK (superseding_entry <> ''),
  reviewer text NOT NULL CHECK (reviewer <> ''),
  reviewed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32),
  CONSTRAINT contest_outcome_superseding CHECK (
    (outcome = 'superseded') = (superseding_entry IS NOT NULL)
  )
);

-- The PROPOSAL and HOLD records of the PROC 2.0.0 draft ("Engine moves,
-- confirmation and the never-list", "Interruption of underway work"), each
-- kept as its canonical JSON beside the columns the store reads. A target
-- has at most one pending proposal per move and a task at most one open
-- hold; a state leaves pending or open once.
CREATE TABLE proposal (
  proposal_id text PRIMARY KEY CHECK (proposal_id <> ''),
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  target text NOT NULL CHECK (target <> ''),
  move text NOT NULL CHECK (move <> ''),
  proposal_state text NOT NULL
    CHECK (proposal_state IN ('pending', 'confirmed', 'rejected', 'withdrawn')),
  record jsonb NOT NULL,
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0)
);
CREATE UNIQUE INDEX proposal_one_pending ON proposal (execution_id, target, move)
  WHERE proposal_state = 'pending';

CREATE TABLE hold (
  hold_id text PRIMARY KEY CHECK (hold_id <> ''),
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  task_execution text NOT NULL CHECK (task_execution <> ''),
  hold_state text NOT NULL CHECK (hold_state IN ('open', 'acknowledged', 'expired', 'released')),
  hold_until timestamptz,
  record jsonb NOT NULL,
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0)
);
CREATE UNIQUE INDEX hold_one_open ON hold (execution_id, task_execution) WHERE hold_state = 'open';
CREATE INDEX hold_due ON hold (hold_until, hold_id) WHERE hold_state = 'open' AND hold_until IS NOT NULL;

-- The points of each appointment an external scheduling system reported to
-- an execution through `notify`, by the appointment's OBJECT_REF as
-- canonical JSON; a cancelled appointment keeps its row and has no point
-- (docs/architecture.md section 7.5).
CREATE TABLE appointment (
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  appointment text NOT NULL CHECK (appointment <> ''),
  start_at timestamptz,
  end_at timestamptz,
  cancelled boolean NOT NULL DEFAULT false,
  CONSTRAINT appointment_cancelled_has_no_point CHECK (
    NOT cancelled OR (start_at IS NULL AND end_at IS NULL)
  ),
  PRIMARY KEY (execution_id, appointment)
);

-- Each dispatch FerroTASK made: the correlation id it generated for the
-- dispatched task execution, which no other dispatch shares (PROC 2.0.0
-- draft, rule E11), and the system operation or organisation endpoint it
-- went to, so a CALLBACK_NOTIFICATION is matched by that id alone and
-- accepted only from that sender (section 7.6). A blocking dispatch that
-- was made stays open until its task ends; every other one is closed when
-- it is recorded. It names no patient. A cancellation a timeout, an exit
-- or the end of the execution records for an open dispatch is owed to its
-- target until it is delivered: cancel_state 'owed', then 'delivered', each
-- attempt that fails counted with the answer it got.
CREATE TABLE dispatch (
  correlation_id uuid PRIMARY KEY,
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  task_execution_id uuid NOT NULL REFERENCES item_execution (item_execution_id),
  service text CHECK (service <> ''),
  operation text CHECK (operation <> ''),
  organisation_namespace text CHECK (organisation_namespace <> ''),
  organisation_id text CHECK (organisation_id <> ''),
  dispatch_state text NOT NULL CHECK (dispatch_state IN ('open', 'closed')),
  sent_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  closed_at timestamptz,
  cancel_state text CHECK (cancel_state IN ('owed', 'delivered')),
  cancel_attempts integer NOT NULL DEFAULT 0 CHECK (cancel_attempts >= 0),
  cancel_next_at timestamptz,
  cancel_failure text,
  callback_refused_at timestamptz,
  callback_refusal text CHECK (callback_refusal <> ''),
  CONSTRAINT dispatch_callback_refused CHECK ((callback_refused_at IS NULL) = (callback_refusal IS NULL)),
  CONSTRAINT dispatch_cancel_owed_when CHECK ((cancel_state = 'owed') = (cancel_next_at IS NOT NULL)),
  CONSTRAINT dispatch_one_target CHECK (
    (service IS NOT NULL AND operation IS NOT NULL
      AND organisation_namespace IS NULL AND organisation_id IS NULL)
    OR (service IS NULL AND operation IS NULL
      AND organisation_namespace IS NOT NULL AND organisation_id IS NOT NULL)
  ),
  CONSTRAINT dispatch_closed_at CHECK ((dispatch_state = 'closed') = (closed_at IS NOT NULL))
);
CREATE INDEX dispatch_by_execution ON dispatch (execution_id);
CREATE UNIQUE INDEX dispatch_one_open ON dispatch (task_execution_id) WHERE dispatch_state = 'open';
CREATE INDEX dispatch_cancel_owed ON dispatch (cancel_next_at) WHERE cancel_state = 'owed';

-- A dispatch keeps its execution, task and sender, and never reopens; once
-- closed only its owed cancellation moves on, and a delivered one stays.
CREATE FUNCTION refuse_dispatch_change() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF (NEW.correlation_id, NEW.execution_id, NEW.task_execution_id, NEW.service, NEW.operation,
      NEW.organisation_namespace, NEW.organisation_id, NEW.sent_at)
    IS DISTINCT FROM (OLD.correlation_id, OLD.execution_id, OLD.task_execution_id, OLD.service,
      OLD.operation, OLD.organisation_namespace, OLD.organisation_id, OLD.sent_at)
    OR (OLD.dispatch_state = 'closed'
      AND (NEW.dispatch_state, NEW.closed_at) IS DISTINCT FROM (OLD.dispatch_state, OLD.closed_at))
    OR OLD.cancel_state = 'delivered'
    OR (OLD.cancel_state = 'owed' AND NEW.cancel_state IS NULL)
  THEN
    RAISE EXCEPTION 'dispatch % keeps its sender and closes once', OLD.correlation_id
      USING ERRCODE = 'check_violation', CONSTRAINT = 'dispatch_keeps_sender';
  END IF;
  RETURN NEW;
END
$$;
CREATE TRIGGER dispatch_keeps_sender BEFORE UPDATE ON dispatch
  FOR EACH ROW EXECUTE FUNCTION refuse_dispatch_change();

-- Each task execution that became available and has not yet been decided
-- by the dispatch lane (section 7.6): a mark per task, made by the store's
-- own trigger in the transaction that makes the task available, so it
-- survives a restart. The lane drops the mark once the task is dispatched
-- or is no system request; a proposed or refused dispatch keeps it, held
-- until the settings move past held_version or a context value of its
-- execution changes. It names no patient.
CREATE TABLE dispatch_due (
  item_execution_id uuid PRIMARY KEY REFERENCES item_execution (item_execution_id)
    ON DELETE CASCADE,
  marked_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  held_version bigint
);

CREATE FUNCTION mark_dispatch_due() RETURNS trigger
LANGUAGE plpgsql AS $mark$
BEGIN
  IF TG_OP = 'UPDATE' AND OLD.state = 'available' THEN
    RETURN NEW;
  END IF;
  INSERT INTO dispatch_due (item_execution_id) VALUES (NEW.item_execution_id)
    ON CONFLICT DO NOTHING;
  RETURN NEW;
END
$mark$;

CREATE TRIGGER item_execution_marks_dispatch_due AFTER INSERT OR UPDATE OF state ON item_execution
  FOR EACH ROW WHEN (NOT NEW.is_group AND NEW.state = 'available')
  EXECUTE FUNCTION mark_dispatch_due();

CREATE FUNCTION rearm_dispatch_due() RETURNS trigger
LANGUAGE plpgsql AS $rearm$
BEGIN
  UPDATE dispatch_due d SET held_version = NULL
    FROM item_execution i
    WHERE i.item_execution_id = d.item_execution_id
      AND i.execution_id = NEW.execution_id AND d.held_version IS NOT NULL;
  RETURN NEW;
END
$rearm$;

CREATE TRIGGER context_value_rearms_dispatch_due
  AFTER INSERT OR UPDATE OF value_state, record, record_sealed ON context_value
  FOR EACH ROW EXECUTE FUNCTION rearm_dispatch_due();

CREATE FUNCTION refuse_proposal_reopen() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.proposal_state <> 'pending'
    OR (NEW.execution_id, NEW.target, NEW.move) IS DISTINCT FROM (OLD.execution_id, OLD.target, OLD.move)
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
    OR (NEW.execution_id, NEW.task_execution, NEW.hold_until)
      IS DISTINCT FROM (OLD.execution_id, OLD.task_execution, OLD.hold_until)
  THEN
    RAISE EXCEPTION 'hold % ends once and keeps its task', OLD.hold_id
      USING ERRCODE = 'check_violation', CONSTRAINT = 'hold_ended_once';
  END IF;
  RETURN NEW;
END
$$;
CREATE TRIGGER hold_ended_once BEFORE UPDATE ON hold
  FOR EACH ROW EXECUTE FUNCTION refuse_hold_reopen();

-- A CHANGE_SET of the REST binding: changes applied all or none and kept
-- as one record (PROC 2.0.0 draft, "REST binding (ITS)", rule R4). The
-- header names the caller and the instant; each member is sealed under its
-- execution's subject key, so an erasure removes it with the execution.
CREATE TABLE change_set (
  change_set_id uuid PRIMARY KEY,
  actor jsonb NOT NULL CHECK (jsonb_typeof(actor) = 'object'),
  applied_time text NOT NULL CHECK (applied_time <> ''),
  member_count integer NOT NULL CHECK (member_count > 0)
);

CREATE TABLE change_set_member (
  member_id uuid PRIMARY KEY,
  change_set_id uuid NOT NULL REFERENCES change_set (change_set_id),
  position integer NOT NULL CHECK (position >= 0),
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  result text NOT NULL CHECK (result <> ''),
  key_id uuid,
  record jsonb CHECK (jsonb_typeof(record) = 'object'),
  record_sealed bytea CHECK (octet_length(record_sealed) > 28),
  seal_algorithm text,
  UNIQUE (change_set_id, position),
  CONSTRAINT change_set_member_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm')),
  CONSTRAINT change_set_member_one_record CHECK ((record IS NULL) <> (record_sealed IS NULL)),
  CONSTRAINT change_set_member_sealed_under_key CHECK (
    (record_sealed IS NULL) = (key_id IS NULL) AND (record_sealed IS NULL) = (seal_algorithm IS NULL)
  )
);
CREATE INDEX change_set_member_by_execution ON change_set_member (execution_id);

-- A row sealed under a subject's key is written only while the key is
-- there, and holds the key's row until its transaction ends (section 8.5):
-- an erasure locks that row first, so it waits for the row and takes it
-- along, and a row written after it is refused. A foreign key does the same
-- where the row goes with the key; these rows outlive it.
CREATE FUNCTION hold_subject_key() RETURNS trigger
LANGUAGE plpgsql AS $hold$
BEGIN
  PERFORM FROM subject_key WHERE key_id = NEW.key_id FOR KEY SHARE;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'subject key % is not held', NEW.key_id
      USING ERRCODE = 'foreign_key_violation', TABLE = TG_TABLE_NAME;
  END IF;
  RETURN NEW;
END
$hold$;

CREATE TRIGGER work_plan_execution_holds_its_key BEFORE INSERT ON work_plan_execution
  FOR EACH ROW WHEN (NEW.key_id IS NOT NULL) EXECUTE FUNCTION hold_subject_key();
CREATE TRIGGER item_execution_holds_its_key BEFORE INSERT ON item_execution
  FOR EACH ROW WHEN (NEW.key_id IS NOT NULL) EXECUTE FUNCTION hold_subject_key();
CREATE TRIGGER context_value_holds_its_key BEFORE INSERT ON context_value
  FOR EACH ROW WHEN (NEW.key_id IS NOT NULL) EXECUTE FUNCTION hold_subject_key();
CREATE TRIGGER change_set_member_holds_its_key BEFORE INSERT ON change_set_member
  FOR EACH ROW WHEN (NEW.key_id IS NOT NULL) EXECUTE FUNCTION hold_subject_key();

-- The subject being erased: the erasure sets ferrotask.erasing_key to the
-- key id of the subject_key row it destroys, for its own transaction
-- (SET LOCAL), and the privacy role's deletes reach only that subject's
-- executions. Unset, they reach nothing.
CREATE FUNCTION erasing_executions() RETURNS SETOF uuid
LANGUAGE sql STABLE
BEGIN ATOMIC
  SELECT execution_id FROM work_plan_execution
  WHERE key_id = nullif(current_setting('ferrotask.erasing_key', true), '')::uuid;
END;

DO $policies$
DECLARE
  table_name text;
BEGIN
  FOREACH table_name IN ARRAY ARRAY[
    'task_plan_execution', 'item_execution', 'context_value', 'scope', 'timer',
    'subscription', 'occurrence', 'watch', 'watch_reread', 'worklist_item', 'proposal',
    'hold', 'appointment', 'dispatch', 'suspension', 'change_set_member'
  ] LOOP
    EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', table_name);
    EXECUTE format(
      'CREATE POLICY %I ON %I FOR ALL TO ferrotask_application USING (true) WITH CHECK (true)',
      table_name || '_application', table_name
    );
    EXECUTE format(
      'CREATE POLICY %I ON %I FOR DELETE TO ferrotask_privacy USING (execution_id IN (SELECT erasing_executions()))',
      table_name || '_erasure', table_name
    );
  END LOOP;
END
$policies$;

-- A commit point keyed to a decision record has no execution: it is erased
-- with its subject's key (docs/architecture.md sections 8.5 and 9.4).
ALTER TABLE commit_point ENABLE ROW LEVEL SECURITY;
CREATE POLICY commit_point_application ON commit_point FOR ALL TO ferrotask_application
  USING (true) WITH CHECK (true);
CREATE POLICY commit_point_erasure ON commit_point FOR DELETE TO ferrotask_privacy
  USING (
    execution_id IN (SELECT erasing_executions())
    OR key_id = nullif(current_setting('ferrotask.erasing_key', true), '')::uuid
  );

-- The jti of each CDS client JWT the CDS Service admitted, as the
-- base64url SHA-256 ferrohealth-smart keys it by, until the end of the
-- window it is accepted in, so a replay on any replica is refused (CDS
-- Hooks 2.0.1, Trusting CDS Clients; docs/architecture.md section 11.2).
-- It holds no token and no subject.
CREATE TABLE cds_jti (
  proof text PRIMARY KEY CHECK (proof ~ '^[A-Za-z0-9_-]{43}$'),
  until timestamptz NOT NULL
);

-- The subjects whose deployed decision modules are due to be evaluated
-- again under the service identity for their A2b outputs (section 10.1,
-- Recomputation): a change touching one of a module's data requirements for
-- the EHR marks that module, and a new task execution of the EHR marks
-- every module (artefact_hash NULL). The scheduler drains the marks, which
-- survive a restart. A mark names the subject by its key alone and goes
-- with it on an erasure.
CREATE TABLE reevaluation (
  mark_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  key_id uuid NOT NULL REFERENCES subject_key (key_id) ON DELETE CASCADE,
  artefact_hash bytea REFERENCES artefact (content_hash),
  marked_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE UNIQUE INDEX reevaluation_once
  ON reevaluation (key_id, coalesce(artefact_hash, '\x'::bytea));

-- A new task execution of an EHR marks every module of that EHR, in the
-- transaction that creates it: the EHR of the task's own key, else of its
-- execution's.
CREATE FUNCTION mark_reevaluation() RETURNS trigger
LANGUAGE plpgsql AS $mark$
DECLARE
  subject uuid := NEW.key_id;
BEGIN
  IF subject IS NULL THEN
    SELECT key_id INTO subject FROM work_plan_execution WHERE execution_id = NEW.execution_id;
  END IF;
  INSERT INTO reevaluation (key_id)
    SELECT key_id FROM subject_key WHERE key_id = subject
    ON CONFLICT DO NOTHING;
  RETURN NEW;
END
$mark$;

CREATE TRIGGER item_execution_marks_reevaluation AFTER INSERT ON item_execution
  FOR EACH ROW WHEN (NOT NEW.is_group)
  EXECUTE FUNCTION mark_reevaluation();

-- The event subscriptions of the PROC 2.0.0 draft's `subscribe` (binding
-- class SUBSCRIPTION): who made each, the https endpoint its events go to,
-- its SUBSCRIPTION_FILTER without its subjects, and the definitions the
-- subscriber's execution- scopes cover (NULL: every definition). A
-- subscription is ended once and kept.
CREATE TABLE event_subscription (
  subscription_id uuid PRIMARY KEY,
  subscriber text NOT NULL CHECK (subscriber <> ''),
  endpoint text NOT NULL CHECK (endpoint LIKE 'https://%'),
  filter jsonb NOT NULL CHECK (jsonb_typeof(filter) = 'object'),
  covered text[],
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  ended_at timestamptz,
  row_version bigint NOT NULL DEFAULT 0 CHECK (row_version >= 0)
);
CREATE INDEX event_subscription_live ON event_subscription (subscription_id)
  WHERE ended_at IS NULL;

CREATE FUNCTION refuse_subscription_change() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF (NEW.subscription_id, NEW.subscriber, NEW.endpoint, NEW.filter, NEW.covered, NEW.created_at)
    IS DISTINCT FROM (OLD.subscription_id, OLD.subscriber, OLD.endpoint, OLD.filter, OLD.covered,
      OLD.created_at)
    OR OLD.ended_at IS NOT NULL
  THEN
    RAISE EXCEPTION 'subscription % keeps its filter and ends once', OLD.subscription_id
      USING ERRCODE = 'check_violation', CONSTRAINT = 'event_subscription_ends_once';
  END IF;
  RETURN NEW;
END
$$;
CREATE TRIGGER event_subscription_ends_once BEFORE UPDATE ON event_subscription
  FOR EACH ROW EXECUTE FUNCTION refuse_subscription_change();

-- The subjects of a subscription's filter: each by its key, its PARTY_REF
-- sealed under that key, so an erasure takes the subject out of the filter.
CREATE TABLE event_subscription_subject (
  subscription_id uuid NOT NULL REFERENCES event_subscription (subscription_id),
  key_id uuid NOT NULL REFERENCES subject_key (key_id) ON DELETE CASCADE,
  party_ref_sealed bytea NOT NULL CHECK (octet_length(party_ref_sealed) > 28),
  seal_algorithm text NOT NULL CHECK (seal_algorithm IN ('aes-256-gcm')),
  PRIMARY KEY (subscription_id, key_id)
);

-- How far each execution's history has reached a subscription's endpoint:
-- every event up to delivered_seq was answered 2xx (PROC 2.0.0 draft, rule
-- R17), and the next delivery waits for next_attempt_at.
CREATE TABLE event_delivery (
  subscription_id uuid NOT NULL REFERENCES event_subscription (subscription_id),
  execution_id uuid NOT NULL REFERENCES work_plan_execution (execution_id),
  delivered_seq bigint NOT NULL CHECK (delivered_seq >= 0),
  attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  next_attempt_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  PRIMARY KEY (subscription_id, execution_id)
);
CREATE INDEX event_delivery_due ON event_delivery (next_attempt_at);
