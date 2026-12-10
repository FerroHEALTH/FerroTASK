-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- Each GDPR Art 22(2) ground of an A2b grant stands with either Art 9(2)
-- ground, (a) or (g), as Art 22(4) requires (docs/architecture.md section
-- 10.2).

ALTER TABLE automation_grant DROP CONSTRAINT contract_needs_consent;
