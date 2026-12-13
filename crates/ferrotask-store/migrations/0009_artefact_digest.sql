-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The SHA-256 of an artefact's canonical bytes, kept beside them, so a
-- reader finds the definition it already parsed by 32 bytes and reads the
-- bytes only the first time. The content hash cannot serve: a test seeds
-- several definitions under one hash in different databases of one process.
-- No specification governs this: our own design.

ALTER TABLE artefact
  ADD COLUMN canonical_digest bytea NOT NULL GENERATED ALWAYS AS (sha256(canonical)) STORED;
