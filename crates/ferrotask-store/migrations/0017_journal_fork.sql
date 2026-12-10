-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The control-plane journal's publisher, replay and fork resolution
-- (docs/architecture.md sections 8.1 and 8.5): the superseded mark of an
-- outbox row, the outbox keys it implies, every row naming its entry by
-- hash, the replay's refusals, and the signer's reads for the state
-- checkpoint. No specification
-- governs this: our own design.

-- A row names its entry by hash, so a superseded row and the entry the
-- replay writes at the same sequence are told apart.
ALTER TABLE journal_outbox ADD CONSTRAINT journal_outbox_entry_hash UNIQUE (entry_hash);

ALTER TABLE setting ADD COLUMN journal_entry bytea;
ALTER TABLE setting DISABLE TRIGGER setting_immutable;
UPDATE setting SET journal_entry = o.entry_hash FROM journal_outbox o WHERE o.seq = setting.journal_seq;
ALTER TABLE setting ENABLE TRIGGER setting_immutable;
ALTER TABLE setting
  DROP CONSTRAINT setting_journal_seq_fkey,
  ALTER COLUMN journal_entry SET NOT NULL,
  ADD CONSTRAINT setting_journal_entry_fkey
    FOREIGN KEY (journal_entry) REFERENCES journal_outbox (entry_hash);

-- The superseded mark: the sequence of the fork record of the `journal
-- resolve-fork` that superseded the row, empty for a live row. A live row is
-- unique by sequence, a superseded row by (sequence, fork record).
ALTER TABLE journal_outbox
  DROP CONSTRAINT journal_outbox_pkey,
  ADD COLUMN superseded_by bigint CHECK (superseded_by > 0);
CREATE UNIQUE INDEX journal_outbox_live ON journal_outbox (seq) WHERE superseded_by IS NULL;
CREATE UNIQUE INDEX journal_outbox_superseded ON journal_outbox (seq, superseded_by)
  WHERE superseded_by IS NOT NULL;
DROP INDEX journal_outbox_unpublished;
CREATE INDEX journal_outbox_unpublished ON journal_outbox (seq)
  WHERE published_at IS NULL AND superseded_by IS NULL;

-- An entry is never changed; the published mark and the superseded mark are
-- each set once, and a superseded row is never marked published.
CREATE OR REPLACE FUNCTION refuse_entry_change() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
BEGIN
  IF (NEW.seq, NEW.prev_hash, NEW.cluster_system_identifier, NEW.cluster_timeline,
      NEW.signing_role, NEW.entry, NEW.signature, NEW.entry_hash, NEW.key_id,
      NEW.signature_algorithm, NEW.hash_algorithm)
     IS DISTINCT FROM
     (OLD.seq, OLD.prev_hash, OLD.cluster_system_identifier, OLD.cluster_timeline,
      OLD.signing_role, OLD.entry, OLD.signature, OLD.entry_hash, OLD.key_id,
      OLD.signature_algorithm, OLD.hash_algorithm)
     OR (OLD.published_at IS NOT NULL AND NEW.published_at IS DISTINCT FROM OLD.published_at)
     OR (OLD.superseded_by IS NOT NULL AND NEW.superseded_by IS DISTINCT FROM OLD.superseded_by)
     OR (OLD.superseded_by IS NOT NULL AND NEW.published_at IS DISTINCT FROM OLD.published_at)
     OR (OLD.published_at IS NOT NULL AND NEW.superseded_by IS NOT NULL) THEN
    RAISE EXCEPTION 'a journal entry is never changed, and each mark is set once'
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END
$refuse$;

GRANT UPDATE (superseded_by) ON journal_outbox TO ferrotask_signer;

-- Each sink entry of a replay window the replay refused (section 25.1): a
-- signature under another role's key or of another algorithm, a broken
-- chain, or an entry type its role may not write. The restore report lists
-- them, and the window is replayed once every sequence in it holds a live
-- outbox row or a refusal. Insert only.
CREATE TABLE journal_refused (
  safe_mode_id bigint NOT NULL REFERENCES safe_mode (safe_mode_id),
  seq bigint NOT NULL CHECK (seq > 0),
  entry_hash bytea CHECK (octet_length(entry_hash) = 32),
  reason text NOT NULL CHECK (reason IN (
    'wrong_role_key', 'signature', 'chain', 'entry_type', 'frame'
  )),
  refused_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  PRIMARY KEY (safe_mode_id, seq)
);
GRANT SELECT, INSERT ON journal_refused TO ferrotask_application;

-- The state checkpoint restates every control-plane row in force; the
-- signer reads the six tables and writes none of them.
GRANT SELECT ON approval, automation_grant, deployment, halt, setting, user_mapping
  TO ferrotask_signer;

-- The signer and privacy roles run the check of section 8.5 before they
-- append, which reads the replay's refusals while safe mode is in effect.
GRANT SELECT ON journal_refused TO ferrotask_signer, ferrotask_privacy;
