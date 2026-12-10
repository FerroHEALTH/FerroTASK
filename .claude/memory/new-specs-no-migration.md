---
name: new-specs-no-migration
description: The new FerroHEALTH PROC and CDS specifications carry no migration path and no compatibility with PROC 1.7.0 or GDL2 2.0.1; FerroTASK is the first real implementation (owner 2026-12-10)
metadata:
  type: project
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

The new FerroHEALTH PROC and CDS specifications carry no migration path and
no compatibility with PROC 1.7.0 or GDL2 2.0.1. No one implemented those in
production, and the big vendors found them not implementable, so FerroTASK
is the first real implementation (owner 2026-12-10).

**Why:** a format nobody runs in production has no users to keep working,
and every shape kept for compatibility would carry a defect of the old text
into the new one.

**How to apply:** design the drafts under `docs/drafts/proc/` and
`docs/drafts/cds/` on their own merits. Write no migration or compatibility
chapter, no translation from GDL2 or PROC 1.7.0 artefacts, and no choice
justified by an old form. GDL2, PROC 1.7.0 and their corpora stay evidence
of what guidelines and plans need, cited by count. FerroTASK's current GDL2
and PROC 1.7.0 engine work (v0.0.2, v0.0.3) implements the patched released
texts and is unaffected. Related: [[new-design-no-legacy]],
[[no-compat-shims]].
