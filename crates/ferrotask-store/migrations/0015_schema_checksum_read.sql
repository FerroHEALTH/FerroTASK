-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- `ferrotask serve` also reads each applied migration's checksum, so it
-- reports the store not ready when an applied migration differs from the
-- one this build carries. No specification governs this: our own design.

GRANT SELECT (checksum) ON _sqlx_migrations TO ferrotask_application;
