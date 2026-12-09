-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- Artefacts, their approvals and A2b grants, deployments, halts and the
-- CDS Hooks user mapping (docs/architecture.md sections 8.1, 10.2, 11.3
-- and 25.10). No specification governs this: our own design.

-- The closed action classes of section 10.1, one per output.
CREATE FUNCTION action_classes_valid(classes jsonb) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT
RETURN jsonb_typeof(classes) = 'object'
  AND NOT jsonb_path_exists(
    classes,
    '$.* ? (@.type() != "string" || !(@ == "order" || @ == "order_cancel" || @ == "discharge_transfer" || @ == "dose_change" || @ == "score" || @ == "worklist_priority" || @ == "observation_note" || @ == "logistics" || @ == "task_cancel" || @ == "other_clinical"))'
  );

-- Insert only; the content hash is the key.
CREATE TABLE artefact (
  content_hash bytea PRIMARY KEY CHECK (octet_length(content_hash) = 32),
  kind text NOT NULL CHECK (kind IN ('gdl2', 'tp')),
  declared_id text NOT NULL CHECK (declared_id <> ''),
  version_label text NOT NULL,
  canonical bytea NOT NULL,
  -- The identities the artefact names as its authors (section 10.2).
  authors text[] NOT NULL,
  uploader text NOT NULL CHECK (uploader <> ''),
  uploaded_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

-- Append only; the current state is the latest row.
CREATE TABLE approval (
  approval_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  state text NOT NULL CHECK (state IN ('draft', 'approved', 'retired')),
  approver text NOT NULL CHECK (approver <> ''),
  approver_role text NOT NULL CHECK (approver_role <> ''),
  approved_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  reason text NOT NULL,
  risk_reference text NOT NULL CHECK (risk_reference <> ''),
  action_classes jsonb NOT NULL CHECK (action_classes_valid(action_classes))
);
CREATE INDEX approval_by_artefact ON approval (artefact_hash, approval_id);

-- Append only; a grant lapses with its hash (section 10.2).
CREATE TABLE automation_grant (
  grant_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  actions text[] NOT NULL CHECK (
    cardinality(actions) > 0 AND actions <@ ARRAY['score', 'worklist_priority']
  ),
  approver text NOT NULL CHECK (approver <> ''),
  granted_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  reason text NOT NULL CHECK (reason <> ''),
  risk_reference text NOT NULL CHECK (risk_reference <> ''),
  -- GDPR Art 22(2) and Art 9(2); Art 22(4) admits a contract ground only
  -- with explicit consent under Art 9(2)(a).
  art22_ground text NOT NULL CHECK (art22_ground IN ('a', 'b', 'c')),
  art9_ground text NOT NULL CHECK (art9_ground IN ('a', 'g')),
  CONSTRAINT contract_needs_consent CHECK (art22_ground <> 'a' OR art9_ground = 'a'),
  measures_reference text NOT NULL CHECK (measures_reference <> ''),
  dpia_reference text NOT NULL CHECK (dpia_reference <> '')
);
CREATE INDEX automation_grant_by_artefact ON automation_grant (artefact_hash, grant_id);

-- One person never uploads and approves alone, and an author never grants
-- A2b on their own artefact; an artefact naming no author cannot be granted
-- (section 10.2).
CREATE FUNCTION refuse_self_approval() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
DECLARE
  uploaded_by text;
  named_authors text[];
BEGIN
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
  reason text NOT NULL CHECK (reason <> '')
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
