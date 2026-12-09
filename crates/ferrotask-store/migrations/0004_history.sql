-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The history, its signed anchors, the signed aggregate heads and the
-- restore epochs (docs/architecture.md sections 8.4 and 8.5), with the
-- row-level policies that hold the retention role to whole, anchored,
-- oldest-first segments and the signer to segments that meet them. No
-- specification governs this: our own design.

-- One row per event of one instance's chain: ids, references and HMAC
-- digests only, every subject identifier sealed (body is the stored
-- record, over which chain_hash is computed). retain_until is set at insert
-- from the retention configured for the event's artefact kind and data
-- category (section 8.1).
CREATE TABLE history (
  instance_id uuid NOT NULL,
  seq bigint NOT NULL CHECK (seq >= 0),
  event_kind text NOT NULL CHECK (event_kind <> ''),
  recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  retain_until timestamptz NOT NULL,
  key_id uuid,
  body bytea NOT NULL,
  prev_hash bytea CHECK (octet_length(prev_hash) = 32),
  chain_hash bytea NOT NULL CHECK (octet_length(chain_hash) = 32),
  CONSTRAINT history_chain_starts_once CHECK ((seq = 0) = (prev_hash IS NULL)),
  PRIMARY KEY (instance_id, seq)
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

-- One signed checkpoint per deleted segment: an Ed25519 signature over the
-- instance, the range, the chain head at the cut and the time.
CREATE TABLE history_anchor (
  anchor_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  instance_id uuid NOT NULL,
  first_seq bigint NOT NULL CHECK (first_seq >= 0),
  last_seq bigint NOT NULL,
  CONSTRAINT history_anchor_range CHECK (first_seq <= last_seq),
  head_hash bytea NOT NULL CHECK (octet_length(head_hash) = 32),
  anchored_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  key_id text NOT NULL CHECK (key_id <> ''),
  signature bytea NOT NULL CHECK (octet_length(signature) = 64)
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
  key_id text NOT NULL CHECK (key_id <> ''),
  signature bytea NOT NULL CHECK (octet_length(signature) = 64)
);

-- Each signed restore epoch, and the record that follows it once the replay
-- has found the lost instances. Both chain to the previous published head
-- as a checkpoint chains to its predecessor.
CREATE TABLE restore_epoch (
  epoch_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  record_kind text NOT NULL CHECK (record_kind IN ('epoch', 'lost_instances')),
  restore_point timestamptz,
  restored_at timestamptz,
  restored_root bytea CHECK (octet_length(restored_root) = 32),
  behind_checkpoint bigint REFERENCES head_checkpoint (checkpoint_id),
  superseded_checkpoints bigint[],
  lost_instances uuid[],
  CONSTRAINT restore_epoch_fields CHECK (
    CASE record_kind
      WHEN 'epoch' THEN restore_point IS NOT NULL AND restored_at IS NOT NULL
        AND restored_root IS NOT NULL AND superseded_checkpoints IS NOT NULL
        AND lost_instances IS NULL AND restore_point <= restored_at
      ELSE lost_instances IS NOT NULL AND restore_point IS NULL AND restored_root IS NULL
    END
  ),
  previous_head bytea NOT NULL CHECK (octet_length(previous_head) = 32),
  key_id text NOT NULL CHECK (key_id <> ''),
  signature bytea NOT NULL CHECK (octet_length(signature) = 64),
  signed_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

ALTER TABLE history ENABLE ROW LEVEL SECURITY;

CREATE POLICY history_read ON history FOR SELECT
  TO ferrotask_application, ferrotask_signer, ferrotask_retention, ferrotask_privacy
  USING (true);

CREATE POLICY history_append ON history FOR INSERT
  TO ferrotask_application, ferrotask_privacy
  WITH CHECK (true);

-- The retention role deletes a row only when its retention has passed and
-- a signed anchor covers it whose range starts at the instance's oldest
-- remaining row, so deletion runs oldest first and never opens a gap.
CREATE POLICY history_purge ON history FOR DELETE
  TO ferrotask_retention
  USING (
    retain_until < clock_timestamp()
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
        AND kept.retain_until >= clock_timestamp()
    )
  );
