-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The store as docs/architecture.md stands after its sixth and seventh
-- reviews: the
-- OPTs an artefact compiled against and its compiled programs (sections 6.8
-- and 8.1), the journal head and safe mode of sections 8.5 and 25.1, the
-- lookup-key version of a subject key (section 25.9), the control-plane
-- rows of artefact and worklist_priority, and the grants of the section 8.5
-- table. No specification governs this: our own design.

-- An upload larger than 1 MiB is refused.
ALTER TABLE artefact
  ADD CONSTRAINT artefact_canonical_size CHECK (octet_length(canonical) <= 1048576),
  ADD COLUMN journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32);

-- Each OPT an artefact compiled against; insert only, the hash is the key.
CREATE TABLE template (
  content_hash bytea PRIMARY KEY CHECK (octet_length(content_hash) = 32),
  template_id text NOT NULL CHECK (template_id <> ''),
  content bytea NOT NULL
);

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

-- An approval and an A2b grant cover the artefact and the OPTs it compiled
-- against; a grant lapses when any of them changes and never revives.
ALTER TABLE approval ADD COLUMN template_hashes bytea[] NOT NULL;
ALTER TABLE automation_grant ADD COLUMN template_hashes bytea[] NOT NULL;

-- One row: the id of the current lookup key, changed only by
-- `keys rotate-lookup` under the journal lock (section 25.9). It is unset
-- until the server records the first lookup key it is configured with.
CREATE TABLE lookup_key (
  only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
  lookup_key_id text CHECK (lookup_key_id <> '')
);
INSERT INTO lookup_key (lookup_key_id) VALUES (NULL);

-- The index names the lookup key it was made under, and the EHR id is kept
-- encrypted under the row's own key for a lookup-key rotation.
ALTER TABLE subject_key
  ADD COLUMN lookup_key_id text NOT NULL CHECK (lookup_key_id <> ''),
  ADD COLUMN ehr_id_sealed bytea NOT NULL CHECK (octet_length(ehr_id_sealed) > 28);

-- A row that is no computed value is a control-plane change and names its
-- journal entry; a computed value carries its priority.
ALTER TABLE worklist_priority
  ADD COLUMN kind text NOT NULL DEFAULT 'value'
    CHECK (kind IN ('value', 'reset', 'contest', 'review', 'pin_clear')),
  ADD COLUMN journal_entry bytea CHECK (octet_length(journal_entry) = 32),
  ADD CONSTRAINT worklist_priority_journalled CHECK ((kind = 'value') = (journal_entry IS NULL)),
  ADD CONSTRAINT worklist_priority_value CHECK (kind <> 'value' OR priority IS NOT NULL);

-- Append only; the current state is the latest row, and only a lift entry
-- ends safe mode (section 25.1).
CREATE TABLE safe_mode (
  safe_mode_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  state text NOT NULL CHECK (state IN ('entered', 'lifted')),
  journal_seq bigint NOT NULL CHECK (journal_seq >= 0),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32),
  lifted_by text CHECK (lifted_by <> ''),
  lifted_at timestamptz,
  CONSTRAINT safe_mode_lift_names_its_lifter CHECK (
    (state = 'lifted') = (lifted_by IS NOT NULL) AND (state = 'lifted') = (lifted_at IS NOT NULL)
  ),
  recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

-- One row: the sequence and hash of the newest journal entry whose change
-- the store holds, moved in the transaction of each control-plane change.
CREATE TABLE journal_head (
  only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
  seq bigint NOT NULL CHECK (seq >= 0),
  entry_hash bytea CHECK (octet_length(entry_hash) = 32),
  CONSTRAINT journal_head_starts_empty CHECK ((seq = 0) = (entry_hash IS NULL))
);
INSERT INTO journal_head (seq, entry_hash) VALUES (0, NULL);

GRANT SELECT, INSERT ON template, compiled_program, safe_mode TO ferrotask_application;
GRANT UPDATE (ehr_index, lookup_key_id) ON subject_key TO ferrotask_application;
GRANT SELECT ON safe_mode TO ferrotask_signer, ferrotask_privacy;
GRANT SELECT, UPDATE ON journal_head
  TO ferrotask_application, ferrotask_signer, ferrotask_privacy;
GRANT SELECT, UPDATE ON lookup_key TO ferrotask_application;
-- The start check reads the cluster identity: the system identifier of the
-- control data, beside the timeline of the current WAL file. PostgreSQL 19
-- lets every role execute pg_control_system(); the grant states the need.
GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system()
  TO ferrotask_application, ferrotask_signer, ferrotask_privacy;
