---
name: ferrotask-state-2026-12-15
description: FerroTASK state on 2026-12-15 that the tracker does not spell out: v0.0.5 released, one console with a definitions area and an operations area, the v0.0.6 and v0.0.7 split, the rPGP move, FerroUI 0.6.12, the owner's overnight hand-over and the measured performance
metadata:
  type: project
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

**v0.0.5 is released.** The GitHub release was published on 2026-12-15 and is marked Latest, and the v0.0.5 milestone is closed. #1033 made the release A/B performance gate measure 480 s, so a later release's gate can judge its window.

**One console, two areas (owner, 2026-12-15, #1036).** `app/ferrotask-console` holds a definitions area, where an author writes and reads work plans, task definitions and decision modules, and an operations area, where an operator runs the service. It is one SMART App Launch 2.2.0 app with standalone and EHR launch and no patient context. `docs/architecture.md` section 12 records it.

**Publication is signed outside FerroTASK (#1062).** The console authors `development` and `release_candidate` versions only; a trusted signer signs a `published` definition with `ferrotask artefact sign` (#1081), and the loader verifies it against one `[[keys.artefact_trust]]` section for plans and modules (#1080). Sections 10.2, 12 and 19 carry it.

**The milestones.** v0.0.6 is the operator console: its operator API, its image, and the store, API and family fixes. v0.0.7 is the console's definitions area: SMART launch, authoring validated by dry run, signed publication, the plan graph and theme on FerroUI 0.6.12, and journeys. v0.1.0 is the first stable release. Section 18 draws them.

**Family moves in flight.** rPGP 0.22 with `ferrohealth-openpgp-pq` 0.2.0 is #1071; both move together. FerroUI v0.6.12, with the plan graph (FerroHEALTH/FerroUI#724) and the FerroTASK theme, is being cut, and #1065 takes it. The `ferrohealth-session` gaps the console waits on are FerroHEALTH/FerroSMART#1253, #1254 and #1255.

**The owner's hand-over.** On the night of 2026-12-15 the owner left the orchestrator in full control: it works the tracker, the docs and the worktree cleanup without asking, within the hard rules.

**Performance, as measured:** CPU per request fell from 35.8 to 6.4 ms, idle transactions from 12.6 to 1.78 a second, and allocations per commit from 83 to 26. The commit-lane allocation budget is the test `crates/ferrotask-cdr/tests/body` (ceiling 30). The listing runs one SQL statement per page.

**How to apply:** read this before the next FerroTASK release or milestone planning step, and keep the budgets above as the floor a change must not regress.
