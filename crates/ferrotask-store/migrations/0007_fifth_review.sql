-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The store as docs/architecture.md stands after its fifth review: the
-- application role's grants of section 8.5, the journal entry each
-- control-plane row names (sections 8.1 and 8.5), the pin a priority row
-- records (section 10.2), and engine commits alone in commit_point
-- (section 9.4). No specification governs this: our own design.

-- The hash of the control-plane journal entry that records the change.
ALTER TABLE approval
  ADD COLUMN journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32);
ALTER TABLE automation_grant
  ADD COLUMN journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32);
ALTER TABLE deployment
  ADD COLUMN journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32);
ALTER TABLE user_mapping
  ADD COLUMN journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32);
ALTER TABLE halt
  ADD COLUMN journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32);
ALTER TABLE erasure_request
  ADD COLUMN journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32);
ALTER TABLE erasure_candidate
  ADD COLUMN decision_journal_entry bytea CHECK (octet_length(decision_journal_entry) = 32),
  ADD CONSTRAINT erasure_candidate_decision_journalled
    CHECK ((decision IS NULL) = (decision_journal_entry IS NULL));
GRANT UPDATE (decision_journal_entry) ON erasure_candidate TO ferrotask_privacy;

-- A reset or a contest pins the item until a clinician clears it.
ALTER TABLE worklist_priority ADD COLUMN pins boolean NOT NULL DEFAULT false;

ALTER TABLE commit_point DROP COLUMN origin;

GRANT SELECT ON history_anchor, head_checkpoint, restore_epoch TO ferrotask_application;
GRANT DELETE ON timer, subscription TO ferrotask_application;

CREATE POLICY history_anchor_application_read ON history_anchor FOR SELECT
  TO ferrotask_application
  USING (true);
