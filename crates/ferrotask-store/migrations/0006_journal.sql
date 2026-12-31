-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The control-plane journal as a transactional outbox, its head and safe
-- mode (docs/architecture.md sections 8.1, 8.5 and 25.1): each change
-- writes its signed entry into journal_outbox in its own transaction,
-- journal_head records the newest entry and the cluster identity of the
-- last control-plane commit, and a safe-mode entry records its replay
-- window. A fork resolution marks rows superseded, and a replay records
-- the window entries it refused. An entry is an OpenPGP v6 signature packet by public-key
-- algorithm ID 30 (RFC 9580 section 5.2.3, RFC 9980) with its key's v6
-- fingerprint, and names its algorithms (section 26). No specification
-- governs this: our own design.

-- One row: the sequence and hash of the newest journal entry whose change
-- the store holds, moved in the transaction of each control-plane change,
-- and the cluster identity of that commit: the system identifier of
-- pg_control_system() and the timeline of the current WAL file. Each is
-- unset until the first commit.
CREATE TABLE journal_head (
  only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
  seq bigint NOT NULL CHECK (seq >= 0),
  entry_hash bytea CHECK (octet_length(entry_hash) = 32),
  CONSTRAINT journal_head_starts_empty CHECK ((seq = 0) = (entry_hash IS NULL)),
  cluster_system_identifier bigint,
  cluster_timeline bigint CHECK (cluster_timeline > 0),
  CONSTRAINT journal_head_identity CHECK (
    (seq = 0) = (cluster_system_identifier IS NULL)
    AND (seq = 0) = (cluster_timeline IS NULL)
  ),
  hash_algorithm text,
  CONSTRAINT journal_head_hash_algorithm CHECK (hash_algorithm IN ('sha-256')),
  CONSTRAINT journal_head_hash_names_its_algorithm CHECK ((entry_hash IS NULL) = (hash_algorithm IS NULL))
);
INSERT INTO journal_head (seq, entry_hash) VALUES (0, NULL);

-- One row per journal entry, written by the acting role in the change's own
-- transaction; only the publisher's mark and the superseded mark are ever
-- set afterwards. The superseded mark is the sequence of the fork record of
-- the `journal resolve-fork` that superseded the row, empty for a live row:
-- a live row is unique by sequence, a superseded row by (sequence, fork
-- record). Every control-plane row names its entry by hash.
CREATE TABLE journal_outbox (
  seq bigint NOT NULL CHECK (seq > 0),
  prev_hash bytea CHECK (octet_length(prev_hash) = 32),
  CONSTRAINT journal_outbox_chain_starts_once CHECK ((seq = 1) = (prev_hash IS NULL)),
  cluster_system_identifier bigint NOT NULL,
  cluster_timeline bigint NOT NULL CHECK (cluster_timeline > 0),
  signing_role text NOT NULL CHECK (signing_role IN ('application', 'privacy', 'signer')),
  entry bytea NOT NULL,
  signature bytea NOT NULL,
  CONSTRAINT journal_outbox_signature_packet CHECK (openpgp_signature_names(signature, 30, key_id)),
  entry_hash bytea NOT NULL CHECK (octet_length(entry_hash) = 32),
  CONSTRAINT journal_outbox_entry_hash UNIQUE (entry_hash),
  published_at timestamptz,
  superseded_by bigint CHECK (superseded_by > 0),
  key_id bytea NOT NULL,
  CONSTRAINT journal_outbox_key_fingerprint CHECK (octet_length(key_id) = 32),
  signature_algorithm text NOT NULL,
  CONSTRAINT journal_outbox_signature_algorithm CHECK (signature_algorithm IN ('openpgp-v6-id30')),
  hash_algorithm text NOT NULL,
  CONSTRAINT journal_outbox_hash_algorithm CHECK (hash_algorithm IN ('sha-256'))
);
CREATE UNIQUE INDEX journal_outbox_live ON journal_outbox (seq) WHERE superseded_by IS NULL;
CREATE UNIQUE INDEX journal_outbox_superseded ON journal_outbox (seq, superseded_by)
  WHERE superseded_by IS NOT NULL;
CREATE INDEX journal_outbox_unpublished ON journal_outbox (seq)
  WHERE published_at IS NULL AND superseded_by IS NULL;
-- The operator actions by signing role (ferrotask_store::audit::actions).
CREATE INDEX journal_outbox_live_by_role ON journal_outbox (signing_role, seq)
  WHERE superseded_by IS NULL;

-- An entry, its key and its algorithm ids are never changed once written;
-- the published mark and the superseded mark are each set once, and a
-- superseded row is never marked published.
CREATE FUNCTION refuse_entry_change() RETURNS trigger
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

CREATE TRIGGER journal_outbox_immutable BEFORE UPDATE ON journal_outbox
  FOR EACH ROW EXECUTE FUNCTION refuse_entry_change();

-- Append only; the current state is the latest row, and only a lift entry
-- ends safe mode (section 25.1). An entry records the replay window: the
-- store's journal_head and the sink's highest sequence when it was entered,
-- and what entered it: a replica's check, a restore epoch, a fork record or
-- an accepted gap of the journal.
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
  recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  window_store_seq bigint CHECK (window_store_seq >= 0),
  window_sink_seq bigint CHECK (window_sink_seq >= 0),
  entered_by text CHECK (
    entered_by IN ('replica', 'restore_epoch', 'fork_record', 'accepted_gap')
  ),
  CONSTRAINT safe_mode_entry_window CHECK (
    (state = 'entered') = (window_store_seq IS NOT NULL)
    AND (state = 'entered') = (window_sink_seq IS NOT NULL)
    AND (state = 'entered') = (entered_by IS NOT NULL)
  )
);

-- Each work plan execution the recovery of a safe mode found lost
-- (section 25.1, step 6): a `ferrotask` workflow_id the CDR names whose
-- execution the store does not hold, so no reference to
-- work_plan_execution. `restore-anchor --lost-instances` signs them into
-- the lost-instance record of the restore epoch. Insert only.
CREATE TABLE lost_instance (
  safe_mode_id bigint NOT NULL REFERENCES safe_mode (safe_mode_id),
  execution_id uuid NOT NULL,
  found_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  PRIMARY KEY (safe_mode_id, execution_id)
);

-- Once per safe mode, the recovery that recomputed the timers of every
-- execution not ended from its state (section 25.1, step 5): how many
-- executions it read and how many timers it armed. Insert only.
CREATE TABLE timer_rearm (
  safe_mode_id bigint PRIMARY KEY REFERENCES safe_mode (safe_mode_id),
  executions bigint NOT NULL CHECK (executions >= 0),
  timers bigint NOT NULL CHECK (timers >= 0),
  rearmed_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

-- Each erasure entry of a safe mode's replay window whose subject key the
-- restored store does not hold, which `erasure replay` could not apply
-- (section 25.1, step 3). The restore report lists them, so the privacy
-- role can make the request again by EHR id. Insert only.
CREATE TABLE erasure_replay_missing (
  safe_mode_id bigint NOT NULL REFERENCES safe_mode (safe_mode_id),
  seq bigint NOT NULL CHECK (seq > 0),
  key_id uuid NOT NULL,
  found_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  PRIMARY KEY (safe_mode_id, seq)
);

-- Each sink entry of a replay window the replay refused (section 25.1): a
-- signature under another role's key, under a key no certificate names (once
-- a person accepted the entry) or of another algorithm, a broken
-- chain, an entry type its role may not write, a frame that does not
-- read, or an artefact upload whose template the CDR now serves with
-- another hash, which names the artefact. The restore report lists them,
-- and the window is replayed once
-- every sequence in it holds a live outbox row or a refusal. Insert only.
CREATE TABLE journal_refused (
  safe_mode_id bigint NOT NULL REFERENCES safe_mode (safe_mode_id),
  seq bigint NOT NULL CHECK (seq > 0),
  entry_hash bytea CHECK (octet_length(entry_hash) = 32),
  reason text NOT NULL CHECK (reason IN (
    'wrong_role_key', 'unknown_key', 'signature', 'chain', 'entry_type', 'frame', 'changed_opt'
  )),
  artefact_hash bytea CHECK (octet_length(artefact_hash) = 32),
  refused_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  PRIMARY KEY (safe_mode_id, seq),
  CONSTRAINT journal_refused_names_the_changed_artefact CHECK (
    (reason = 'changed_opt') = (artefact_hash IS NOT NULL)
  )
);

-- The last reading of the whole sink in a safe mode (section 8.5): the
-- digest of the sink's last record, its highest journal entry, the subject
-- keys its erasures name, and why the lift is refused when it is. The lift
-- compares the digest with the sink's last record and asks the store for the
-- keys. One row per safe mode, replaced by each later reading.
CREATE TABLE sink_reading (
  safe_mode_id bigint PRIMARY KEY REFERENCES safe_mode (safe_mode_id),
  last_record bytea CHECK (octet_length(last_record) = 32),
  highest_seq bigint CHECK (highest_seq > 0),
  highest_entry bytea CHECK (octet_length(highest_entry) = 32),
  erased_keys uuid[] NOT NULL,
  refusal text CHECK (refusal <> ''),
  read_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  CONSTRAINT sink_reading_names_the_highest_entry CHECK (
    (highest_seq IS NULL) = (highest_entry IS NULL)
  )
);

-- Whether a fork record superseded the journal entry with hash `named`: a
-- control-plane row naming such an entry no longer takes effect (section
-- 8.5). It runs as its owner, the schema owner, with its search path
-- pinned and the temporary schema last, so a role that reads a
-- control-plane table tells a live row from a superseded one without
-- reading the outbox; it answers that boolean and nothing else.
CREATE FUNCTION journal_entry_superseded(named bytea) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp
RETURN EXISTS (
  SELECT 1 FROM journal_outbox o
  WHERE o.entry_hash = journal_entry_superseded.named AND o.superseded_by IS NOT NULL
);
