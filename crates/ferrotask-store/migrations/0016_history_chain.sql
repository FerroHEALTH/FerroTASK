-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- Each history row names the artefact kind and the data category its
-- retention follows (docs/architecture.md section 8.1), and both enter the
-- row's chain hash (section 8.4). No specification governs this: our own
-- design.

ALTER TABLE history
  ADD COLUMN artefact_kind text NOT NULL,
  ADD CONSTRAINT history_artefact_kind CHECK (artefact_kind IN ('gdl2', 'tp')),
  ADD COLUMN data_category text NOT NULL,
  ADD CONSTRAINT history_data_category CHECK (data_category <> '');
