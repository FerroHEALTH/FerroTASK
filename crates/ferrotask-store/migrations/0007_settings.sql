-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The runtime settings of docs/architecture.md section 25.11 (owner
-- decision 16): one row per settings group and settings version, append
-- only, the current value the latest approved row per group, each row
-- written with its journal entry in the change's own transaction, and a
-- refused row names the person who refused it, as its journal entry does.
-- No specification governs this: our own design.

CREATE TABLE setting (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  setting_group text NOT NULL CHECK (setting_group IN (
    'terminology', 'decision_record', 'automation', 'retention', 'journal',
    'cds_clients', 'cdr', 'systems', 'limits', 'locale', 'roles', 'worklist'
  )),
  schema_version integer NOT NULL CHECK (schema_version > 0),
  value jsonb NOT NULL,
  state text NOT NULL CHECK (state IN ('proposed', 'approved', 'refused', 'withdrawn')),
  -- The approved row this value replaces (the If-Match), none for a seed.
  replaces bigint REFERENCES setting (id),
  -- The proposal an approval, refusal or withdrawal decides.
  proposal bigint REFERENCES setting (id),
  CONSTRAINT setting_decides_a_proposal CHECK ((state = 'proposed') = (proposal IS NULL) OR state = 'approved'),
  proposer text NOT NULL CHECK (proposer <> ''),
  approver text CHECK (approver <> ''),
  CONSTRAINT setting_approved_by_someone CHECK ((state = 'approved') = (approver IS NOT NULL)),
  recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  journal_seq bigint NOT NULL,
  journal_entry bytea NOT NULL REFERENCES journal_outbox (entry_hash),
  refuser text CHECK (refuser <> ''),
  CONSTRAINT setting_refused_by_someone CHECK ((state = 'refused') = (refuser IS NOT NULL))
);
CREATE INDEX setting_current ON setting (setting_group, id DESC) WHERE state = 'approved';
CREATE INDEX setting_open_proposals ON setting (proposal) WHERE proposal IS NOT NULL;

-- A settings row is never changed or deleted, whoever asks.
CREATE FUNCTION refuse_setting_change() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
BEGIN
  RAISE EXCEPTION 'a settings row is never changed or deleted'
    USING ERRCODE = 'insufficient_privilege';
END
$refuse$;

CREATE TRIGGER setting_immutable BEFORE UPDATE OR DELETE ON setting
  FOR EACH ROW EXECUTE FUNCTION refuse_setting_change();
