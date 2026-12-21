---
name: ferroui
description: "Every console draws in FerroUI's @ferrohealth/ui on Laravel for Rust, Inertia and React, pinned exactly; one uniform design, shared components, every console moves in lockstep with every FerroUI release, screenshots read and reviewed; owner 2026-10-18 and 2026-12-18"
metadata:
  type: project
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

Every FerroHEALTH console, FerroTASK's `app/ferrotask-console` among them,
is a Laravel for Rust app with Inertia and React drawn in FerroUI's
`@ferrohealth/ui` (FerroHEALTH/FerroUI), pinned exactly from npm, never a
submodule or a path dependency (owner, 2026-10-18; the stack, owner
2026-12-18).

- **One uniform design.** Each component is styled to one type scale,
  spacing, radius, hover and focus treatment, so the consoles read as one
  family. Each product keeps only its own brand palette.
- **Shared, never single use.** A component this console needs and FerroUI
  lacks is filed on FerroUI (label `component`) and built there, never as a
  local one-off ([[ferroui-in-scope-for-components]]).
- **Every console moves in lockstep.** Every FerroUI release is rolled out
  to every console at once: a pin-bump pull request in each repository,
  merged together, so no console runs an older FerroUI than the others.
  Only the pin, its API changes and the visual fixes it brings change in
  that pull request; anything else found is filed on this tracker.
- **Look at the screens, not only the code.** The `console` job of `ci.yml`
  captures every page at 1440 px light and dark and on a phone; each image
  is read against the approved design, every defect (overflow, bad
  wrapping, misalignment, dead space, contrast) is fixed and recaptured,
  and the orchestrator reviews the screenshots before a merge or tag.

`.claude/rules/console-ui.md` is the console's rule under this memory.
