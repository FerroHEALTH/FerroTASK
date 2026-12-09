-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- A refused settings row names the person who refused it
-- (docs/architecture.md section 25.11), as its journal entry does. No
-- specification governs this: our own design.

ALTER TABLE setting
  ADD COLUMN refuser text CHECK (refuser <> ''),
  ADD CONSTRAINT setting_refused_by_someone CHECK ((state = 'refused') = (refuser IS NOT NULL));
