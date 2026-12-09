-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- `ferrotask serve` runs as the application role and never as the schema
-- owner, so it cannot migrate; it reads which migrations the owner applied
-- and reports the store not ready while any is missing. No specification
-- governs this: our own design.

GRANT SELECT (version, success) ON _sqlx_migrations TO ferrotask_application;
