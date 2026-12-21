-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The history, its signed anchors, the signed aggregate heads and the
-- restore epochs (docs/architecture.md sections 8.4 and 8.5), with the
-- row-level policies that hold the retention role to whole, anchored,
-- oldest-first segments and the signer to segments that meet them.
--
-- Each anchor, checkpoint and restore epoch is an OpenPGP v6 signature
-- packet (RFC 9580 section 5.2.3) by the composite ML-DSA-65+Ed25519 of
-- RFC 9980 (public-key algorithm ID 30), with the v6 fingerprint of its key
-- (RFC 9580 section 5.5.4.3). Every signature, chain hash and sealed value
-- names its algorithm, and a check admits only the ids this build knows
-- (sections 8 and 26). No specification governs the columns: our own
-- design.

-- Whether `packet` is exactly one OpenPGP-format signature packet of
-- version 6 by public-key algorithm `algorithm` whose hashed area names
-- `issuer` in an Issuer Fingerprint subpacket (RFC 9580 sections 4.2,
-- 5.2.3 and 5.2.3.35). It reads the packet's framing only; the verifier
-- checks the signature itself.
CREATE FUNCTION openpgp_signature_names(packet bytea, algorithm integer, issuer bytea)
RETURNS boolean
LANGUAGE plpgsql IMMUTABLE STRICT PARALLEL SAFE AS $names$
DECLARE
  total bigint := octet_length(packet);
  length_octet integer;
  body bigint;
  body_length bigint;
  area_end bigint;
  position bigint;
  sub_length bigint;
  sub_type integer;
BEGIN
  -- 0xC2: the OpenPGP packet format with tag 2, a signature (section 4.2).
  IF total < 2 OR get_byte(packet, 0) <> 194 THEN
    RETURN false;
  END IF;
  length_octet := get_byte(packet, 1);
  IF length_octet < 192 THEN
    body := 2;
    body_length := length_octet;
  ELSIF length_octet < 224 THEN
    IF total < 3 THEN
      RETURN false;
    END IF;
    body := 3;
    body_length := ((length_octet - 192) << 8) + get_byte(packet, 2) + 192;
  ELSIF length_octet = 255 THEN
    IF total < 6 THEN
      RETURN false;
    END IF;
    body := 6;
    body_length := (get_byte(packet, 2)::bigint << 24) + (get_byte(packet, 3) << 16)
      + (get_byte(packet, 4) << 8) + get_byte(packet, 5);
  ELSE
    -- A partial body length is never a signature packet's (section 4.2.1.4).
    RETURN false;
  END IF;
  IF body + body_length <> total OR body_length < 8 THEN
    RETURN false;
  END IF;
  -- Version, signature type, public-key algorithm, hash algorithm, and the
  -- four-octet length of the hashed subpacket area (section 5.2.3).
  IF get_byte(packet, body::integer) <> 6
     OR get_byte(packet, (body + 2)::integer) <> algorithm THEN
    RETURN false;
  END IF;
  position := body + 8;
  area_end := position + (get_byte(packet, (body + 4)::integer)::bigint << 24)
    + (get_byte(packet, (body + 5)::integer) << 16)
    + (get_byte(packet, (body + 6)::integer) << 8)
    + get_byte(packet, (body + 7)::integer);
  IF area_end > total THEN
    RETURN false;
  END IF;
  -- Each subpacket: its length (section 5.2.3.7), then its type, the high
  -- bit the critical flag.
  WHILE position < area_end LOOP
    length_octet := get_byte(packet, position::integer);
    IF length_octet < 192 THEN
      sub_length := length_octet;
      position := position + 1;
    ELSIF length_octet < 255 THEN
      IF position + 1 >= area_end THEN
        RETURN false;
      END IF;
      sub_length := ((length_octet - 192) << 8) + get_byte(packet, (position + 1)::integer) + 192;
      position := position + 2;
    ELSE
      IF position + 4 >= area_end THEN
        RETURN false;
      END IF;
      sub_length := (get_byte(packet, (position + 1)::integer)::bigint << 24)
        + (get_byte(packet, (position + 2)::integer) << 16)
        + (get_byte(packet, (position + 3)::integer) << 8)
        + get_byte(packet, (position + 4)::integer);
      position := position + 5;
    END IF;
    IF sub_length < 1 OR position + sub_length > area_end THEN
      RETURN false;
    END IF;
    sub_type := get_byte(packet, position::integer) & 127;
    -- Issuer Fingerprint: the type, the key version 6 and 32 octets.
    IF sub_type = 33 AND sub_length = 34
       AND get_byte(packet, (position + 1)::integer) = 6
       AND substring(packet FROM (position + 3)::integer FOR 32) = issuer THEN
      RETURN true;
    END IF;
    position := position + sub_length;
  END LOOP;
  RETURN false;
END
$names$;

-- One row per event of one instance's chain: ids, references and HMAC
-- digests only, every subject identifier sealed. chain_hash is the hash of
-- the row's frame (ferrotask_store::chain, section 8.4), over the body as
-- stored. The row names the artefact kind and data category its retention
-- follows (section 8.1), and history_expired below decides its expiry.
CREATE TABLE history (
  instance_id uuid NOT NULL,
  seq bigint NOT NULL CHECK (seq >= 1),
  event_kind text NOT NULL CHECK (event_kind <> ''),
  recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  artefact_kind text NOT NULL,
  CONSTRAINT history_artefact_kind CHECK (artefact_kind IN ('cds', 'tp')),
  data_category text NOT NULL,
  CONSTRAINT history_data_category CHECK (data_category <> ''),
  key_id uuid,
  body bytea NOT NULL,
  prev_hash bytea CHECK (octet_length(prev_hash) = 32),
  chain_hash bytea NOT NULL CHECK (octet_length(chain_hash) = 32),
  CONSTRAINT history_chain_starts_once CHECK ((seq = 1) = (prev_hash IS NULL)),
  PRIMARY KEY (instance_id, seq),
  hash_algorithm text NOT NULL,
  CONSTRAINT history_hash_algorithm CHECK (hash_algorithm IN ('sha-256')),
  seal_algorithm text,
  CONSTRAINT history_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm')),
  CONSTRAINT history_seal_names_its_key CHECK ((key_id IS NULL) = (seal_algorithm IS NULL))
);

-- A history row is never changed, whoever asks (section 8.4).
CREATE FUNCTION refuse_history_update() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
BEGIN
  RAISE EXCEPTION 'a history row is never changed'
    USING ERRCODE = 'insufficient_privilege';
END
$refuse$;

CREATE TRIGGER history_immutable BEFORE UPDATE ON history
  FOR EACH ROW EXECUTE FUNCTION refuse_history_update();

-- The HISTORY_SEGMENT records of each work plan execution's history (PROC
-- 2.0.0 draft, "History model"): contiguous ranges of the instance's chain,
-- the first at sequence 1, each naming the one before it, closed when the
-- next opens at 10,000 events or when the work plan execution ends, and
-- never changed once closed. A chain of no work plan execution (a decision
-- record, a subject key) has none.
CREATE TABLE history_segment (
  segment_id uuid PRIMARY KEY,
  instance_id uuid NOT NULL,
  first_seq bigint NOT NULL CHECK (first_seq >= 1),
  last_seq bigint,
  CONSTRAINT history_segment_range CHECK (last_seq IS NULL OR last_seq >= first_seq),
  CONSTRAINT history_segment_size CHECK (last_seq IS NULL OR last_seq - first_seq < 10000),
  previous_segment uuid,
  CONSTRAINT history_segment_first CHECK ((previous_segment IS NULL) = (first_seq = 1)),
  ends_execution boolean NOT NULL DEFAULT false,
  CONSTRAINT history_segment_end_is_closed CHECK (NOT ends_execution OR last_seq IS NOT NULL),
  UNIQUE (instance_id, first_seq)
);
CREATE UNIQUE INDEX history_segment_one_open ON history_segment (instance_id)
  WHERE last_seq IS NULL;

-- A segment is closed once and never changes after (the draft's rule 2).
CREATE FUNCTION refuse_segment_change() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
BEGIN
  IF (NEW.segment_id, NEW.instance_id, NEW.first_seq, NEW.previous_segment)
     IS DISTINCT FROM (OLD.segment_id, OLD.instance_id, OLD.first_seq, OLD.previous_segment)
     OR OLD.last_seq IS NOT NULL OR NEW.last_seq IS NULL THEN
    RAISE EXCEPTION 'a history segment is closed once and never changes after'
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END
$refuse$;

CREATE TRIGGER history_segment_closed_once BEFORE UPDATE ON history_segment
  FOR EACH ROW EXECUTE FUNCTION refuse_segment_change();

-- One signed checkpoint per deleted segment: a signature over the
-- instance, the range, the chain head at the cut and the time.
CREATE TABLE history_anchor (
  anchor_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  instance_id uuid NOT NULL,
  first_seq bigint NOT NULL CHECK (first_seq >= 1),
  last_seq bigint NOT NULL,
  CONSTRAINT history_anchor_range CHECK (first_seq <= last_seq),
  head_hash bytea NOT NULL CHECK (octet_length(head_hash) = 32),
  anchored_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  key_id bytea NOT NULL,
  CONSTRAINT history_anchor_key_fingerprint CHECK (octet_length(key_id) = 32),
  signature bytea NOT NULL,
  CONSTRAINT history_anchor_signature_packet CHECK (openpgp_signature_names(signature, 30, key_id)),
  signature_algorithm text NOT NULL,
  CONSTRAINT history_anchor_signature_algorithm CHECK (signature_algorithm IN ('openpgp-v6-id30')),
  hash_algorithm text NOT NULL,
  CONSTRAINT history_anchor_hash_algorithm CHECK (hash_algorithm IN ('sha-256'))
);
CREATE INDEX history_anchor_by_instance ON history_anchor (instance_id, first_seq);

-- Each signed aggregate head: every active chain's head as a leaf, sorted
-- by instance id, and the RFC 6962 Merkle root over them.
CREATE TABLE head_checkpoint (
  checkpoint_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  signed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  leaf_count integer NOT NULL CHECK (leaf_count >= 0),
  leaves jsonb NOT NULL CHECK (jsonb_typeof(leaves) = 'array'),
  CONSTRAINT head_checkpoint_counts_its_leaves CHECK (jsonb_array_length(leaves) = leaf_count),
  merkle_root bytea NOT NULL CHECK (octet_length(merkle_root) = 32),
  previous_root bytea CHECK (octet_length(previous_root) = 32),
  key_id bytea NOT NULL,
  CONSTRAINT head_checkpoint_key_fingerprint CHECK (octet_length(key_id) = 32),
  signature bytea NOT NULL,
  CONSTRAINT head_checkpoint_signature_packet CHECK (openpgp_signature_names(signature, 30, key_id)),
  signature_algorithm text NOT NULL,
  CONSTRAINT head_checkpoint_signature_algorithm CHECK (signature_algorithm IN ('openpgp-v6-id30')),
  hash_algorithm text NOT NULL,
  CONSTRAINT head_checkpoint_hash_algorithm CHECK (hash_algorithm IN ('sha-256')),
  -- Set once the sink holds the checkpoint: the signer commits it, appends
  -- it under the sink lock and then marks it, so a run that cannot reach
  -- the sink leaves it for the next run.
  published_at timestamptz
);
CREATE INDEX head_checkpoint_unpublished ON head_checkpoint (checkpoint_id)
  WHERE published_at IS NULL;

-- A head checkpoint is never changed, and its published mark is set once.
CREATE FUNCTION refuse_checkpoint_change() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
BEGIN
  IF (NEW.checkpoint_id, NEW.signed_at, NEW.leaf_count, NEW.leaves, NEW.merkle_root,
      NEW.previous_root, NEW.key_id, NEW.signature, NEW.signature_algorithm, NEW.hash_algorithm)
     IS DISTINCT FROM
     (OLD.checkpoint_id, OLD.signed_at, OLD.leaf_count, OLD.leaves, OLD.merkle_root,
      OLD.previous_root, OLD.key_id, OLD.signature, OLD.signature_algorithm, OLD.hash_algorithm)
     OR OLD.published_at IS NOT NULL THEN
    RAISE EXCEPTION 'a head checkpoint is never changed, and is marked published once'
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END
$refuse$;

CREATE TRIGGER head_checkpoint_immutable BEFORE UPDATE ON head_checkpoint
  FOR EACH ROW EXECUTE FUNCTION refuse_checkpoint_change();

-- Each signed restore epoch, and the record that follows it once the
-- recovery has found the lost instances (section 8.5). An epoch holds the
-- restore point, the restored chain heads as leaves with their RFC 6962
-- Merkle root, the newest published checkpoint the store still holds and
-- the roots of every published checkpoint after it, which it supersedes. A
-- lost-instance record holds the lost instance ids, sorted, with the root
-- over them. Each chains to the previous published head as a checkpoint
-- chains to its predecessor, names its journal entry by hash, and is
-- committed first and then published under the sink lock, which sets its
-- published mark once.
CREATE TABLE restore_epoch (
  epoch_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  record_kind text NOT NULL CHECK (record_kind IN ('epoch', 'lost_instances')),
  restore_point timestamptz,
  restored_at timestamptz,
  restored_leaves jsonb CHECK (jsonb_typeof(restored_leaves) = 'array'),
  behind_checkpoint bigint REFERENCES head_checkpoint (checkpoint_id),
  superseded_roots bytea[],
  lost_instances uuid[],
  CONSTRAINT restore_epoch_fields CHECK (
    CASE record_kind
      WHEN 'epoch' THEN restore_point IS NOT NULL AND restored_at IS NOT NULL
        AND restored_leaves IS NOT NULL AND superseded_roots IS NOT NULL
        AND lost_instances IS NULL AND restore_point <= restored_at
      ELSE lost_instances IS NOT NULL AND restore_point IS NULL AND restored_at IS NULL
        AND restored_leaves IS NULL AND superseded_roots IS NULL AND behind_checkpoint IS NULL
    END
  ),
  merkle_root bytea NOT NULL CHECK (octet_length(merkle_root) = 32),
  previous_head bytea NOT NULL CHECK (octet_length(previous_head) = 32),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32),
  key_id bytea NOT NULL,
  CONSTRAINT restore_epoch_key_fingerprint CHECK (octet_length(key_id) = 32),
  signature bytea NOT NULL,
  CONSTRAINT restore_epoch_signature_packet CHECK (openpgp_signature_names(signature, 30, key_id)),
  signed_at timestamptz NOT NULL,
  signature_algorithm text NOT NULL,
  CONSTRAINT restore_epoch_signature_algorithm CHECK (signature_algorithm IN ('openpgp-v6-id30')),
  hash_algorithm text NOT NULL,
  CONSTRAINT restore_epoch_hash_algorithm CHECK (hash_algorithm IN ('sha-256')),
  published_at timestamptz
);

-- A restore epoch is never changed, and its published mark is set once.
CREATE FUNCTION refuse_epoch_change() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
BEGIN
  IF (NEW.epoch_id, NEW.record_kind, NEW.restore_point, NEW.restored_at, NEW.restored_leaves,
      NEW.behind_checkpoint, NEW.superseded_roots, NEW.lost_instances, NEW.merkle_root,
      NEW.previous_head, NEW.journal_entry, NEW.key_id, NEW.signature, NEW.signed_at,
      NEW.signature_algorithm, NEW.hash_algorithm)
     IS DISTINCT FROM
     (OLD.epoch_id, OLD.record_kind, OLD.restore_point, OLD.restored_at, OLD.restored_leaves,
      OLD.behind_checkpoint, OLD.superseded_roots, OLD.lost_instances, OLD.merkle_root,
      OLD.previous_head, OLD.journal_entry, OLD.key_id, OLD.signature, OLD.signed_at,
      OLD.signature_algorithm, OLD.hash_algorithm)
     OR OLD.published_at IS NOT NULL THEN
    RAISE EXCEPTION 'a restore epoch is never changed, and is marked published once'
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END
$refuse$;

CREATE TRIGGER restore_epoch_immutable BEFORE UPDATE ON restore_epoch
  FOR EACH ROW EXECUTE FUNCTION refuse_epoch_change();

-- Whether `entry` is past its retention under the latest approved
-- `retention` setting (sections 8.1 and 25.11): its recording instant plus
-- the longest period of every entry whose set table group, artefact kind
-- and data category all match the row, or the default period when none
-- matches. A contest and its outcome on a decision record's chain follow
-- the decision record. With no approved row, or a row of a schema version
-- this function does not read, nothing expires, and a decision record whose
-- uid a running execution holds (result_held) does not expire either. It reads the setting each time it runs, so
-- a changed period applies to the next purge; plpgsql, since the setting
-- table is created after this file.
CREATE FUNCTION history_expired(entry history) RETURNS boolean
LANGUAGE plpgsql STABLE AS $expired$
DECLARE
  latest record;
  period_days integer;
BEGIN
  SELECT schema_version, value INTO latest FROM setting
  WHERE setting_group = 'retention' AND state = 'approved'
  ORDER BY id DESC LIMIT 1;
  IF NOT FOUND OR latest.schema_version <> 1 THEN
    RETURN false;
  END IF;
  IF entry.event_kind IN ('decision_record', 'cds_feedback', 'contest', 'contest_outcome',
    'unattended_act')
    AND result_held(entry.instance_id) THEN
    RETURN false;
  END IF;
  SELECT max((period ->> 'days')::integer) INTO period_days
  FROM jsonb_array_elements(latest.value -> 'periods') AS period
  WHERE (period ->> 'table_group' IS NULL OR period ->> 'table_group' =
          CASE WHEN entry.event_kind IN ('decision_record', 'cds_feedback', 'contest', 'contest_outcome',
    'unattended_act')
            THEN 'decision_record' ELSE 'history' END)
    AND (period ->> 'artefact_kind' IS NULL OR period ->> 'artefact_kind' = entry.artefact_kind)
    AND (period ->> 'data_category' IS NULL OR period ->> 'data_category' = entry.data_category);
  period_days := coalesce(period_days, (latest.value ->> 'default_days')::integer);
  RETURN entry.recorded_at + make_interval(days => period_days) < clock_timestamp();
END
$expired$;

ALTER TABLE history ENABLE ROW LEVEL SECURITY;

CREATE POLICY history_read ON history FOR SELECT
  TO ferrotask_application, ferrotask_signer, ferrotask_retention, ferrotask_privacy
  USING (true);

CREATE POLICY history_append ON history FOR INSERT
  TO ferrotask_application, ferrotask_privacy
  WITH CHECK (true);

-- The retention role deletes a row only when history_expired says its
-- retention has passed and
-- a signed anchor covers it whose range starts at the instance's oldest
-- remaining row, so deletion runs oldest first and never opens a gap.
CREATE POLICY history_purge ON history FOR DELETE
  TO ferrotask_retention
  USING (
    history_expired(history)
    AND EXISTS (
      SELECT FROM history_anchor anchor
      WHERE anchor.instance_id = history.instance_id
        AND history.seq BETWEEN anchor.first_seq AND anchor.last_seq
        AND anchor.first_seq = (
          SELECT min(oldest.seq) FROM history oldest
          WHERE oldest.instance_id = history.instance_id
        )
    )
  );

ALTER TABLE history_anchor ENABLE ROW LEVEL SECURITY;

CREATE POLICY history_anchor_read ON history_anchor FOR SELECT
  TO ferrotask_signer, ferrotask_retention
  USING (true);

CREATE POLICY history_anchor_application_read ON history_anchor FOR SELECT
  TO ferrotask_application
  USING (true);

-- The signer anchors only a segment the purge may delete: it starts at the
-- instance's oldest remaining row, every row in it is past its retention,
-- and the head hash is the chain hash of its last row.
CREATE POLICY history_anchor_sign ON history_anchor FOR INSERT
  TO ferrotask_signer
  WITH CHECK (
    first_seq = (
      SELECT min(oldest.seq) FROM history oldest
      WHERE oldest.instance_id = history_anchor.instance_id
    )
    AND head_hash = (
      SELECT cut.chain_hash FROM history cut
      WHERE cut.instance_id = history_anchor.instance_id
        AND cut.seq = history_anchor.last_seq
    )
    AND NOT EXISTS (
      SELECT FROM history kept
      WHERE kept.instance_id = history_anchor.instance_id
        AND kept.seq BETWEEN history_anchor.first_seq AND history_anchor.last_seq
        AND NOT history_expired(kept)
    )
    -- A work plan execution's history goes only once the execution has
    -- ended, and only as whole segments (the PROC 2.0.0 draft's rule 2).
    AND (
      NOT EXISTS (
        SELECT FROM history_segment segment
        WHERE segment.instance_id = history_anchor.instance_id
      )
      OR (
        EXISTS (
          SELECT FROM history_segment ended
          WHERE ended.instance_id = history_anchor.instance_id AND ended.ends_execution
        )
        AND EXISTS (
          SELECT FROM history_segment cut
          WHERE cut.instance_id = history_anchor.instance_id
            AND cut.last_seq = history_anchor.last_seq
        )
      )
    )
  );

ALTER TABLE history_segment ENABLE ROW LEVEL SECURITY;

CREATE POLICY history_segment_read ON history_segment FOR SELECT
  TO ferrotask_application, ferrotask_signer, ferrotask_retention, ferrotask_privacy
  USING (true);

CREATE POLICY history_segment_open ON history_segment FOR INSERT
  TO ferrotask_application, ferrotask_privacy
  WITH CHECK (true);

CREATE POLICY history_segment_close ON history_segment FOR UPDATE
  TO ferrotask_application, ferrotask_privacy
  USING (true) WITH CHECK (true);

-- The retention role deletes a segment record once the purge has removed
-- every row of its range.
CREATE POLICY history_segment_purge ON history_segment FOR DELETE
  TO ferrotask_retention
  USING (
    last_seq IS NOT NULL
    AND NOT EXISTS (
      SELECT FROM history kept
      WHERE kept.instance_id = history_segment.instance_id
        AND kept.seq BETWEEN history_segment.first_seq AND history_segment.last_seq
    )
  );

-- The card and suggestion UUIDs each CDS Hooks call issued, beside the
-- decision record their result is (sections 8.4 and 11.2): a version 5 UUID
-- cannot be read back to its namespace, so feedback joins the record by
-- these rows. Each names the calling client's iss, the hook instance and
-- the CDR subject the call's user mapping named; none holds a patient
-- identifier. A row goes with its decision record (`retention::purge`).
CREATE TABLE hook_card (
  card_uuid uuid PRIMARY KEY,
  decision_uid uuid NOT NULL,
  card_name text NOT NULL CHECK (card_name <> ''),
  artefact_hash bytea NOT NULL REFERENCES artefact (content_hash),
  service_id text NOT NULL CHECK (service_id <> ''),
  client_iss text NOT NULL CHECK (client_iss <> ''),
  hook_instance text NOT NULL CHECK (hook_instance <> ''),
  cdr_subject text NOT NULL CHECK (cdr_subject <> ''),
  issued_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX hook_card_decision ON hook_card (decision_uid);
-- The cards issued per day, which the operator counts (ferrotask_store::daily).
CREATE INDEX hook_card_issued ON hook_card (issued_at);

CREATE TABLE hook_suggestion (
  card_uuid uuid NOT NULL REFERENCES hook_card (card_uuid) ON DELETE CASCADE,
  suggestion_uuid uuid NOT NULL,
  suggestion_name text NOT NULL CHECK (suggestion_name <> ''),
  PRIMARY KEY (card_uuid, suggestion_uuid)
);

-- Each CDS Hooks feedback item a client sent for a card FerroTASK issued to
-- it (section 11.2): the outcome, the accepted suggestions and the override
-- reason's code, kept beside the card for the acceptance and override rates
-- per artefact. The whole item, the user's comment among it, is sealed into
-- the decision record's own chain as a `cds_feedback` event, never here.
CREATE TABLE hook_feedback (
  feedback_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  card_uuid uuid NOT NULL REFERENCES hook_card (card_uuid) ON DELETE CASCADE,
  outcome text NOT NULL CHECK (outcome IN ('accepted', 'overridden')),
  accepted_suggestions uuid[] NOT NULL,
  CONSTRAINT hook_feedback_accepted CHECK ((outcome = 'accepted') = (cardinality(accepted_suggestions) > 0)),
  override_system text,
  override_code text,
  CONSTRAINT hook_feedback_reason CHECK ((override_system IS NULL) = (override_code IS NULL)),
  outcome_at timestamptz NOT NULL,
  received_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX hook_feedback_card ON hook_feedback (card_uuid);

-- Each action of an accepted suggestion, offered once on the worklist of
-- the clinician the card was issued to (section 11.2). Feedback names no
-- user, so it commits nothing and activates nothing: the clinician
-- completes a draft_entry or confirms a plan_activation under their own
-- token, or dismisses the offer.
CREATE TABLE action_offer (
  offer_id uuid PRIMARY KEY,
  card_uuid uuid NOT NULL REFERENCES hook_card (card_uuid) ON DELETE CASCADE,
  suggestion_uuid uuid NOT NULL,
  action_name text NOT NULL CHECK (action_name <> ''),
  cdr_subject text NOT NULL CHECK (cdr_subject <> ''),
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'completed', 'dismissed')),
  offered_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  UNIQUE (card_uuid, suggestion_uuid, action_name)
);
CREATE INDEX action_offer_subject ON action_offer (cdr_subject) WHERE state = 'pending';
