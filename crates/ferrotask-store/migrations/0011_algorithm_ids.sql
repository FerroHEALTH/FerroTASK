-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- Post-quantum signatures and algorithm ids (docs/architecture.md sections
-- 8 and 26). The anchors, checkpoints, restore epochs and journal entries
-- move from 64-byte Ed25519 signatures to OpenPGP v6 signature packets
-- (RFC 9580 section 5.2.3) by the composite ML-DSA-65+Ed25519 of RFC 9980
-- (public-key algorithm ID 30), each with the v6 fingerprint of its key
-- (RFC 9580 section 5.5.4.3). Every signature, chain hash, Merkle root,
-- HMAC digest, sealed value and wrapped key names its algorithm, and a
-- check admits only the ids this build knows. No specification governs the
-- columns: our own design.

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

-- The signed records. Each table is written only by the signer or a
-- journal writer, and no build has written one yet, so the key id changes
-- type in place.
ALTER TABLE history_anchor
  DROP CONSTRAINT history_anchor_signature_check,
  DROP CONSTRAINT history_anchor_key_id_check,
  ALTER COLUMN key_id TYPE bytea USING decode(key_id, 'hex'),
  ADD CONSTRAINT history_anchor_key_fingerprint CHECK (octet_length(key_id) = 32),
  ADD COLUMN signature_algorithm text NOT NULL,
  ADD CONSTRAINT history_anchor_signature_algorithm CHECK (signature_algorithm IN ('openpgp-v6-id30')),
  ADD CONSTRAINT history_anchor_signature_packet CHECK (openpgp_signature_names(signature, 30, key_id)),
  ADD COLUMN hash_algorithm text NOT NULL,
  ADD CONSTRAINT history_anchor_hash_algorithm CHECK (hash_algorithm IN ('sha-256'));

ALTER TABLE head_checkpoint
  DROP CONSTRAINT head_checkpoint_signature_check,
  DROP CONSTRAINT head_checkpoint_key_id_check,
  ALTER COLUMN key_id TYPE bytea USING decode(key_id, 'hex'),
  ADD CONSTRAINT head_checkpoint_key_fingerprint CHECK (octet_length(key_id) = 32),
  ADD COLUMN signature_algorithm text NOT NULL,
  ADD CONSTRAINT head_checkpoint_signature_algorithm CHECK (signature_algorithm IN ('openpgp-v6-id30')),
  ADD CONSTRAINT head_checkpoint_signature_packet CHECK (openpgp_signature_names(signature, 30, key_id)),
  ADD COLUMN hash_algorithm text NOT NULL,
  ADD CONSTRAINT head_checkpoint_hash_algorithm CHECK (hash_algorithm IN ('sha-256'));

ALTER TABLE restore_epoch
  DROP CONSTRAINT restore_epoch_signature_check,
  DROP CONSTRAINT restore_epoch_key_id_check,
  ALTER COLUMN key_id TYPE bytea USING decode(key_id, 'hex'),
  ADD CONSTRAINT restore_epoch_key_fingerprint CHECK (octet_length(key_id) = 32),
  ADD COLUMN signature_algorithm text NOT NULL,
  ADD CONSTRAINT restore_epoch_signature_algorithm CHECK (signature_algorithm IN ('openpgp-v6-id30')),
  ADD CONSTRAINT restore_epoch_signature_packet CHECK (openpgp_signature_names(signature, 30, key_id)),
  ADD COLUMN hash_algorithm text NOT NULL,
  ADD CONSTRAINT restore_epoch_hash_algorithm CHECK (hash_algorithm IN ('sha-256'));

ALTER TABLE journal_outbox
  DROP CONSTRAINT journal_outbox_signature_check,
  ADD COLUMN key_id bytea NOT NULL,
  ADD CONSTRAINT journal_outbox_key_fingerprint CHECK (octet_length(key_id) = 32),
  ADD COLUMN signature_algorithm text NOT NULL,
  ADD CONSTRAINT journal_outbox_signature_algorithm CHECK (signature_algorithm IN ('openpgp-v6-id30')),
  ADD CONSTRAINT journal_outbox_signature_packet CHECK (openpgp_signature_names(signature, 30, key_id)),
  ADD COLUMN hash_algorithm text NOT NULL,
  ADD CONSTRAINT journal_outbox_hash_algorithm CHECK (hash_algorithm IN ('sha-256'));

-- An entry's key and algorithm ids are as immutable as the entry.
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
     OR OLD.published_at IS NOT NULL THEN
    RAISE EXCEPTION 'a journal entry is never changed, and is marked published once'
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END
$refuse$;

-- The chains: each history row and the journal head name the hash of
-- their chain.
ALTER TABLE history
  ADD COLUMN hash_algorithm text NOT NULL,
  ADD CONSTRAINT history_hash_algorithm CHECK (hash_algorithm IN ('sha-256')),
  ADD COLUMN seal_algorithm text,
  ADD CONSTRAINT history_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm')),
  ADD CONSTRAINT history_seal_names_its_key CHECK ((key_id IS NULL) = (seal_algorithm IS NULL));

ALTER TABLE journal_head
  ADD COLUMN hash_algorithm text,
  ADD CONSTRAINT journal_head_hash_algorithm CHECK (hash_algorithm IN ('sha-256')),
  ADD CONSTRAINT journal_head_hash_names_its_algorithm CHECK ((entry_hash IS NULL) = (hash_algorithm IS NULL));

-- The HMAC indexes of an EHR id, each beside the lookup key that made it.
ALTER TABLE subject_key
  ADD COLUMN ehr_index_algorithm text NOT NULL,
  ADD CONSTRAINT subject_key_ehr_index_algorithm CHECK (ehr_index_algorithm IN ('hmac-sha-256')),
  ADD COLUMN wrap_algorithm text NOT NULL,
  ADD CONSTRAINT subject_key_wrap_algorithm CHECK (wrap_algorithm IN ('aes-256-gcm')),
  ADD COLUMN seal_algorithm text NOT NULL,
  ADD CONSTRAINT subject_key_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm'));

ALTER TABLE erasure_request
  ADD COLUMN lookup_key_id text NOT NULL CHECK (lookup_key_id <> ''),
  ADD COLUMN ehr_index_algorithm text NOT NULL,
  ADD CONSTRAINT erasure_request_ehr_index_algorithm CHECK (ehr_index_algorithm IN ('hmac-sha-256'));

ALTER TABLE erasure_candidate
  ADD COLUMN lookup_key_id text NOT NULL CHECK (lookup_key_id <> ''),
  ADD COLUMN ehr_index_algorithm text NOT NULL,
  ADD CONSTRAINT erasure_candidate_ehr_index_algorithm CHECK (ehr_index_algorithm IN ('hmac-sha-256'));

-- The values sealed under an EHR's key.
ALTER TABLE plan_instance
  ADD COLUMN seal_algorithm text NOT NULL,
  ADD CONSTRAINT plan_instance_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm'));

ALTER TABLE commit_point
  ADD COLUMN seal_algorithm text,
  ADD CONSTRAINT commit_point_seal_algorithm CHECK (seal_algorithm IN ('aes-256-gcm')),
  ADD CONSTRAINT commit_point_seal_names_its_value CHECK (
    (composition_uid_sealed IS NULL) = (seal_algorithm IS NULL)
  );

-- A lookup-key rotation re-writes an index and its algorithm together.
GRANT UPDATE (ehr_index_algorithm) ON subject_key TO ferrotask_application;
