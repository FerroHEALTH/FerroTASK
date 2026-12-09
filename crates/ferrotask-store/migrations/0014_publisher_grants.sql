-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The signer and privacy roles each run the publisher of
-- docs/architecture.md section 8.5, so each reads the outbox and sets its
-- published mark. No specification governs this: our own design.

GRANT SELECT ON journal_outbox TO ferrotask_signer, ferrotask_privacy;
GRANT UPDATE (published_at) ON journal_outbox TO ferrotask_signer, ferrotask_privacy;
