<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

---
name: ferrotask-owner-decisions
description: FerroTASK is a generic engine with no clinical content, contains no AI, self-hostable or Cadasto-hosted, BUSL-1.1 (owner 2026-12-09)
metadata:
  type: project
---

Owner, 2026-12-09, on the FerroTASK regulatory study:
- **Generic engine.** FerroTASK runs guidelines and task plans the customer authors. Cadasto ships no clinical content and makes no medical claim, the MDCG 2019-11 §3.1 position that keeps the engine outside the MDR. Every README, doc and talk keeps to that intended purpose.
- **No AI.** FerroTASK contains no AI; rules are authored by people and executed deterministically, so the AI Act is out of scope (Recital 12).
- **Hosting** works as for every family product: customers self-host, and Cadasto may host it.
- **Licence** is BUSL-1.1, like the rest of the family.
- Still open, to be researched for the best design: whether the viewer shows or edits priority-category data (EHDS EHR-system status), and whether anything may commit care-changing results without a clinician.

**How to apply:** design FerroTASK and word its docs to these points; never add shipped clinical content or a medical claim without the owner. Related: [[product-scope]].

**Examples (owner, 2026-12-09):** FerroTASK ships example task plans and guidelines for development, testing and demos only, never for production or real-world clinical use. Each example is marked that way in its file and in the docs. Prefer borrowing them, vendored verbatim with a PROVENANCE.md each, from openly licensed sources: openEHR/gdl-guideline-models (Apache-2.0), the openEHR specification examples (keep their CC licence, never modify CC BY-ND text) and the openEHR Task Planning example archetypes (use only once their licence is confirmed).

**Viewer and automation (owner, 2026-12-09):** the viewer is an operator console with no patient data; clinicians see results in their own EHR through CDS Hooks cards and a worklist API, with an explanation endpoint by reference. The full automation policy ships from the start ("we should not lower the scope"): proposals and logistics on by default, unattended score commits and reprioritisation implemented but off by default behind a per-artefact grant from a non-author clinical approver plus a deployment switch, and the never-allowed list (unattended orders and the like) refused in the engine.
