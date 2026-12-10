-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- An A2b grant is looked up by its artefact hash and the set of OPT hashes
-- it was approved against (docs/architecture.md sections 8.1 and 10.2). No
-- specification governs this: our own design.

DROP INDEX automation_grant_by_artefact;
CREATE INDEX automation_grant_by_artefact_and_templates
  ON automation_grant (artefact_hash, template_hashes, grant_id);
