-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The control-plane journal as a transactional outbox (docs/architecture.md
-- sections 8.1 and 8.5, after the eighth review): each change writes its
-- signed entry into journal_outbox in its own transaction, journal_head
-- records the cluster identity of the last control-plane commit, and a
-- safe-mode entry records its replay window. No specification governs this:
-- our own design.

-- The cluster identity: the system identifier of pg_control_system() and
-- the timeline of the current WAL file. Unset until the first commit.
ALTER TABLE journal_head
  ADD COLUMN cluster_system_identifier bigint,
  ADD COLUMN cluster_timeline bigint CHECK (cluster_timeline > 0),
  ADD CONSTRAINT journal_head_identity CHECK (
    (seq = 0) = (cluster_system_identifier IS NULL)
    AND (seq = 0) = (cluster_timeline IS NULL)
  );

-- One row per journal entry, written by the acting role in the change's own
-- transaction; only the publisher's mark is ever set afterwards.
CREATE TABLE journal_outbox (
  seq bigint PRIMARY KEY CHECK (seq > 0),
  prev_hash bytea CHECK (octet_length(prev_hash) = 32),
  CONSTRAINT journal_outbox_chain_starts_once CHECK ((seq = 1) = (prev_hash IS NULL)),
  cluster_system_identifier bigint NOT NULL,
  cluster_timeline bigint NOT NULL CHECK (cluster_timeline > 0),
  signing_role text NOT NULL CHECK (signing_role IN ('application', 'privacy', 'signer')),
  entry bytea NOT NULL,
  signature bytea NOT NULL CHECK (octet_length(signature) = 64),
  entry_hash bytea NOT NULL CHECK (octet_length(entry_hash) = 32),
  published_at timestamptz
);
CREATE INDEX journal_outbox_unpublished ON journal_outbox (seq) WHERE published_at IS NULL;

-- An entry is never changed once written; the published mark is set once.
CREATE FUNCTION refuse_entry_change() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
BEGIN
  IF (NEW.seq, NEW.prev_hash, NEW.cluster_system_identifier, NEW.cluster_timeline,
      NEW.signing_role, NEW.entry, NEW.signature, NEW.entry_hash)
     IS DISTINCT FROM
     (OLD.seq, OLD.prev_hash, OLD.cluster_system_identifier, OLD.cluster_timeline,
      OLD.signing_role, OLD.entry, OLD.signature, OLD.entry_hash)
     OR OLD.published_at IS NOT NULL THEN
    RAISE EXCEPTION 'a journal entry is never changed, and is marked published once'
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END
$refuse$;

CREATE TRIGGER journal_outbox_immutable BEFORE UPDATE ON journal_outbox
  FOR EACH ROW EXECUTE FUNCTION refuse_entry_change();

-- A safe-mode entry records the replay window: the store's journal_head and
-- the sink's highest sequence when it was entered.
ALTER TABLE safe_mode
  ADD COLUMN window_store_seq bigint CHECK (window_store_seq >= 0),
  ADD COLUMN window_sink_seq bigint CHECK (window_sink_seq >= 0),
  ADD CONSTRAINT safe_mode_entry_window CHECK (
    (state = 'entered') = (window_store_seq IS NOT NULL)
    AND (state = 'entered') = (window_sink_seq IS NOT NULL)
  );

GRANT SELECT, INSERT ON journal_outbox TO ferrotask_application;
GRANT UPDATE (published_at) ON journal_outbox TO ferrotask_application;
GRANT INSERT ON journal_outbox TO ferrotask_signer, ferrotask_privacy;
GRANT INSERT ON safe_mode TO ferrotask_signer;
