-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- Artefacts, the OPTs they compiled against and their compiled programs,
-- their approvals and A2b grants, deployments, halts and the CDS Hooks user
-- mapping (docs/architecture.md sections 6.8, 8.1, 10.2, 11.3 and 25.10).
-- Each control-plane row names the hash of the journal entry that records
-- its change (sections 8.1 and 8.5). No specification governs this: our
-- own design.

-- The closed action classes of section 10.1, one per output.
CREATE FUNCTION action_classes_valid(classes jsonb) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT
RETURN jsonb_typeof(classes) = 'object'
  AND NOT jsonb_path_exists(
    classes,
    '$.* ? (@.type() != "string" || !(@ == "order" || @ == "order_cancel" || @ == "discharge_transfer" || @ == "dose_change" || @ == "score" || @ == "observation_note" || @ == "logistics" || @ == "other_clinical"))'
  );

-- Insert only; the content hash is the key. An upload larger than 1 MiB is
-- refused.
CREATE TABLE artefact (
  content_hash bytea PRIMARY KEY CHECK (octet_length(content_hash) = 32),
  kind text NOT NULL CHECK (kind IN ('cds', 'tp')),
  declared_id text NOT NULL CHECK (declared_id <> ''),
  -- The parts of the declared identifier list_definitions filters by (PROC
  -- 2.0.0 draft, "Definition identifiers" and "Definition operations"; the
  -- CDS 3.0.0 draft's module-id has the same namespace and concept), NULL
  -- where the identifier holds none. A module has no definition class.
  namespace text GENERATED ALWAYS AS (
    CASE WHEN strpos(declared_id, '::') > 0 THEN split_part(declared_id, '::', 1) END
  ) STORED,
  concept text GENERATED ALWAYS AS (
    CASE kind
      WHEN 'tp' THEN substring(declared_id FROM '::openEHR-PROC-[A-Z_]+\.([^.]+)\.v[0-9]')
      ELSE substring(declared_id FROM '::([^.]+)\.v[0-9]')
    END
  ) STORED,
  definition_class text GENERATED ALWAYS AS (
    CASE kind
      WHEN 'tp' THEN substring(declared_id FROM '::openEHR-PROC-(WORK_PLAN|TASK_DEFINITION)\.')
    END
  ) STORED,
  -- The lifecycle state the description declares at upload, NULL when it
  -- declares none; a move in artefact_lifecycle supersedes it.
  declared_state text CHECK (
    declared_state IN ('development', 'release_candidate', 'published', 'deprecated', 'rejected')
  ),
  version_label text NOT NULL,
  canonical bytea NOT NULL,
  CONSTRAINT artefact_canonical_size CHECK (octet_length(canonical) <= 1048576),
  -- The content hash names the canonical bytes, so a parse cached under it
  -- never goes stale. An artefact's canonical form leaves its
  -- `authentication` out (CDS 3.0.0 draft, Canonical form; PROC 2.0.0
  -- draft, "Approval and publication").
  CONSTRAINT artefact_content_hash CHECK (content_hash = sha256(canonical)),
  -- The artefact's root `authentication` member as RFC 8785 JSON: a
  -- module's signature is verified with it against the canonical bytes, and
  -- a definition's approvals are read from it; NULL when it carries none.
  authentication bytea,
  CONSTRAINT artefact_authentication CHECK (octet_length(authentication) <= 1048576),
  -- The identities the artefact names as its authors (section 10.2).
  authors text[] NOT NULL,
  uploader text NOT NULL CHECK (uploader <> ''),
  uploaded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32)
);
-- The list_definitions filters and the kind, each read by its own index.
CREATE INDEX artefact_by_namespace ON artefact (namespace, uploaded_at);
CREATE INDEX artefact_by_concept ON artefact (concept, uploaded_at);
CREATE INDEX artefact_by_definition_class ON artefact (definition_class, uploaded_at);
CREATE INDEX artefact_by_declared_state ON artefact (declared_state, uploaded_at);
CREATE INDEX artefact_by_kind ON artefact (kind, uploaded_at);

-- Each OPT an artefact compiled against; insert only, the hash is the key.
CREATE TABLE template (
  content_hash bytea PRIMARY KEY CHECK (octet_length(content_hash) = 32),
  template_id text NOT NULL CHECK (template_id <> ''),
  content bytea NOT NULL
);

-- Each OPT an artefact compiled against at its upload, by the two hashes;
-- insert only. An approval and a grant cover these (section 10.2).
CREATE TABLE artefact_template (
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  template_hash bytea NOT NULL REFERENCES template (content_hash),
  PRIMARY KEY (artefact_hash, template_hash)
);

-- Each definition a Task Planning definition's dependencies () names (PROC
-- 2.0.0 draft, "`PROC_DEFINITION` class"), written with its upload; insert
-- only. list_definitions finds the definitions that reference one by it.
CREATE TABLE artefact_dependency (
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  dependency text NOT NULL CHECK (dependency <> ''),
  PRIMARY KEY (artefact_hash, dependency)
);
CREATE INDEX artefact_dependency_by_dependency ON artefact_dependency (dependency, artefact_hash);

-- Append only; a Task Planning definition's lifecycle state is the latest
-- row, its description's state while it has none. Only the moves that keep
-- its identifier valid are recorded (PROC 2.0.0 draft, "Versioning").
CREATE TABLE artefact_lifecycle (
  lifecycle_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  state text NOT NULL CHECK (state IN ('deprecated', 'rejected')),
  set_by text NOT NULL CHECK (set_by <> ''),
  set_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32)
);
CREATE INDEX artefact_lifecycle_by_artefact ON artefact_lifecycle (artefact_hash, lifecycle_id);

-- The compiled program of section 6.8, keyed by the artefact hash and the
-- hashes of the OPTs it compiled against; insert only.
CREATE TABLE compiled_program (
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  template_hashes bytea[] NOT NULL,
  engine_version text NOT NULL CHECK (engine_version <> ''),
  program bytea NOT NULL,
  compiled_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  PRIMARY KEY (artefact_hash, template_hashes)
);

-- Append only; the current state is the latest row. An approval and an A2b
-- grant cover the artefact and the OPTs it compiled against.
CREATE TABLE approval (
  approval_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  state text NOT NULL CHECK (state IN ('draft', 'approved', 'retired')),
  approver text NOT NULL CHECK (approver <> ''),
  approver_role text NOT NULL CHECK (approver_role <> ''),
  approved_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  reason text NOT NULL,
  risk_reference text NOT NULL CHECK (risk_reference <> ''),
  action_classes jsonb NOT NULL CHECK (action_classes_valid(action_classes)),
  -- The signature of each confirmed operation, by `service/operation`, as
  -- the systems setting declared it at the approval (section 7.6).
  operation_signatures jsonb NOT NULL DEFAULT '{}' CHECK (
    jsonb_typeof(operation_signatures) = 'object'
    AND NOT jsonb_path_exists(operation_signatures, '$.* ? (@.type() != "string")')
  ),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32),
  template_hashes bytea[] NOT NULL
);
CREATE INDEX approval_by_artefact ON approval (artefact_hash, approval_id);

-- Append only; a grant lapses when the artefact hash or any OPT hash
-- changes, never revives, and is looked up by the artefact hash and the set
-- of OPT hashes it was approved against (section 10.2). A withdrawal is a
-- row of its own naming the grant it withdraws, with the grant's facts and
-- who withdrew it and why; the latest row on a program is the one in force.
CREATE TABLE automation_grant (
  grant_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  state text NOT NULL CHECK (state IN ('enabled', 'withdrawn')),
  withdraws bigint REFERENCES automation_grant (grant_id),
  CONSTRAINT automation_grant_withdrawal_names_grant
    CHECK ((state = 'withdrawn') = (withdraws IS NOT NULL)),
  actions text[] NOT NULL CHECK (
    cardinality(actions) > 0 AND actions <@ ARRAY['score', 'priority']
  ),
  -- The plan items whose priority a grant on a work plan definition covers
  -- (the governance profile, "Grants on plans").
  tasks text[] NOT NULL DEFAULT '{}',
  CONSTRAINT automation_grant_priority_names_tasks
    CHECK (('priority' = ANY (actions)) = (cardinality(tasks) > 0)),
  -- The outputs a score grant covers, each of class score (the governance
  -- profile, AUTOMATION_GRANT.outputs).
  outputs text[] NOT NULL DEFAULT '{}',
  CONSTRAINT automation_grant_score_names_outputs
    CHECK (('score' = ANY (actions)) = (cardinality(outputs) > 0)),
  approver text NOT NULL CHECK (approver <> ''),
  granted_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  reason text NOT NULL CHECK (reason <> ''),
  risk_reference text NOT NULL CHECK (risk_reference <> ''),
  -- GDPR Art 22(2) and Art 9(2) in the spelling of the CDS draft's
  -- ART22_GROUND and ART9_GROUND: Art 22(4) admits each Art 22(2) ground
  -- with either Art 9(2) ground.
  art22_ground text NOT NULL CHECK (
    art22_ground IN ('contract', 'law', 'explicit_consent')
  ),
  art9_ground text NOT NULL CHECK (
    art9_ground IN ('explicit_consent', 'substantial_public_interest')
  ),
  measures_reference text NOT NULL CHECK (measures_reference <> ''),
  dpia_reference text NOT NULL CHECK (dpia_reference <> ''),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32),
  template_hashes bytea[] NOT NULL
);
CREATE INDEX automation_grant_by_artefact_and_templates
  ON automation_grant (artefact_hash, template_hashes, grant_id);

-- One person never uploads and approves alone, and an author never grants
-- A2b on their own artefact; an artefact naming no author cannot be granted
-- (section 10.2).
CREATE FUNCTION refuse_self_approval() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
DECLARE
  uploaded_by text;
  named_authors text[];
BEGIN
  -- A withdrawal only narrows what acts, so anyone the service admits takes it.
  IF TG_TABLE_NAME = 'automation_grant' AND NEW.state = 'withdrawn' THEN
    RETURN NEW;
  END IF;
  SELECT uploader, authors INTO uploaded_by, named_authors
    FROM artefact WHERE content_hash = NEW.artefact_hash;
  IF NEW.approver = uploaded_by THEN
    RAISE EXCEPTION 'the approver uploaded the artefact'
      USING ERRCODE = 'check_violation', CONSTRAINT = 'approver_not_uploader';
  END IF;
  IF TG_TABLE_NAME = 'automation_grant' THEN
    IF cardinality(named_authors) = 0 THEN
      RAISE EXCEPTION 'the artefact names no author'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'grant_needs_author';
    END IF;
    IF NEW.approver = ANY (named_authors) THEN
      RAISE EXCEPTION 'the approver is an author of the artefact'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'approver_not_author';
    END IF;
  END IF;
  RETURN NEW;
END
$refuse$;

CREATE TRIGGER approval_not_self BEFORE INSERT ON approval
  FOR EACH ROW EXECUTE FUNCTION refuse_self_approval();
CREATE TRIGGER automation_grant_not_self BEFORE INSERT ON automation_grant
  FOR EACH ROW EXECUTE FUNCTION refuse_self_approval();

-- Versioned rows: which approved artefact serves which hooks, guideline
-- sets, triggers, timeouts and runtime windows.
CREATE TABLE deployment (
  deployment_id uuid NOT NULL,
  version integer NOT NULL CHECK (version > 0),
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  settings jsonb NOT NULL CHECK (jsonb_typeof(settings) = 'object'),
  set_by text NOT NULL CHECK (set_by <> ''),
  set_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  -- A withdrawn version ends the deployment: it serves nothing and takes no
  -- further version.
  withdrawn boolean NOT NULL DEFAULT false,
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32),
  PRIMARY KEY (deployment_id, version)
);

-- Append only; the current state is the latest row (section 25.10).
CREATE TABLE halt (
  halt_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  scope text NOT NULL CHECK (scope IN ('artefact', 'global')),
  artefact_hash bytea REFERENCES artefact (content_hash),
  CONSTRAINT halt_scope_names_artefact CHECK ((scope = 'global') = (artefact_hash IS NULL)),
  halted boolean NOT NULL,
  set_by text NOT NULL CHECK (set_by <> ''),
  set_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  reason text NOT NULL CHECK (reason <> ''),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32)
);

-- Versioned rows; a change takes effect only when a second administrator,
-- who is not its proposer, approves it (sections 11.3 and 12).
CREATE TABLE user_mapping (
  mapping_id uuid NOT NULL,
  version integer NOT NULL CHECK (version > 0),
  client_iss text NOT NULL CHECK (client_iss <> ''),
  user_id text NOT NULL CHECK (user_id <> ''),
  cdr_subject text NOT NULL CHECK (cdr_subject <> ''),
  state text NOT NULL CHECK (state IN ('proposed', 'approved', 'retired')),
  set_by text NOT NULL CHECK (set_by <> ''),
  set_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32),
  PRIMARY KEY (mapping_id, version)
);

CREATE FUNCTION refuse_self_mapping_approval() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
DECLARE
  proposer text;
BEGIN
  IF NEW.state = 'approved' THEN
    SELECT set_by INTO proposer FROM user_mapping
      WHERE mapping_id = NEW.mapping_id AND state = 'proposed'
      ORDER BY version DESC LIMIT 1;
    IF proposer IS NULL THEN
      RAISE EXCEPTION 'the mapping has no proposal to approve'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'mapping_approval_needs_proposal';
    END IF;
    IF proposer = NEW.set_by THEN
      RAISE EXCEPTION 'the proposer cannot approve their own mapping'
        USING ERRCODE = 'check_violation', CONSTRAINT = 'mapping_approver_not_proposer';
    END IF;
  END IF;
  RETURN NEW;
END
$refuse$;

CREATE TRIGGER user_mapping_second_administrator BEFORE INSERT ON user_mapping
  FOR EACH ROW EXECUTE FUNCTION refuse_self_mapping_approval();
