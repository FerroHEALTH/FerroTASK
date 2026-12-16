---
name: ferroui
description: "Every console draws in FerroUI, pinned exactly; one uniform design, shared components, server-rendered, every console moves in lockstep with every FerroUI release, screenshots read and reviewed; owner 2026-10-18"
metadata:
  type: project
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

Every FerroHEALTH console, FerroTASK's `app/ferrotask-console` among them,
draws in FerroUI, the shared component library (`ferrohealth-ui` on
crates.io, FerroHEALTH/FerroUI), pinned exactly (`=0.6.x`) from crates.io,
never a submodule or a path dependency (owner, 2026-10-18).

- **One uniform design.** Each component is styled to one type scale,
  spacing, radius, hover and focus treatment, so the consoles read as one
  family. Each product keeps only its own brand palette (FerroTASK's theme
  is #1052).
- **Shared, never single use.** A component this console needs and FerroUI
  lacks is filed on FerroUI (label `component`) and built there, never as a
  local one-off ([[ferroui-in-scope-for-components]]).
- **Every console is server-rendered** (owner, 2026-10-29, FerroUI #510,
  [[family-architecture]]): a navigation is one document, an in-page change
  a FerroUI module, and no console carries WebAssembly.
- **Every console moves in lockstep.** Every FerroUI release is rolled out
  to every console at once: a pin-bump pull request in each repository,
  merged together, so no console runs an older FerroUI than the others.
  Only the pin, its API changes and the visual fixes it brings change in
  that pull request; anything else found is filed on this tracker.
- **Look at the screens, not only the code.** Every UI change captures every
  screen at 1440 and 390 px, light and dark, plus hover, focus and open
  states; each image is read, every defect (overflow, bad wrapping,
  misalignment, dead space, contrast) is fixed and recaptured, and the
  orchestrator reviews the screenshots before a merge or tag. The browser
  journeys that take them automatically are #89.
- **Theme choice:** in the preferences and the user menu, read and written
  through `ferrohealth_ui::theme`, kept in a cookie and written on `<html>`
  as `data-theme`, with no top-bar toggle.

`.claude/rules/console-ui.md` is the console's rule under this memory.
