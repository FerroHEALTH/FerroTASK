---
name: product-scope
description: "What FerroTASK is (FerroHEALTH's PROC 2.0.0 and CDS 3.0.0 drafts over an openEHR CDR, with its console), that it is released on the 0.0.x line with docs/architecture.md as the record, and the RETIRED and PAUSED status and CC BY-ND 3.0 licence of the openEHR Task Planning specifications"
metadata:
  type: project
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

FerroTASK is a pure-Rust task planning and decision support server for
openEHR. It executes work plans written to FerroHEALTH's Task Planning
2.0.0 draft and evaluates decision modules written to its CDS 3.0.0 draft
(`docs/drafts/`), which replace PROC Release-1.7.0 and GDL2 2.0.1 by the
owner decision of 2026-12-10; it implements no GDL2 and no Decision
Language. Both read the patient's data by archetype and template path, so
FerroTASK reads from and commits to an openEHR CDR over ITS-REST and holds
no clinical record of its own. Its console (`app/ferrotask-console`) is
drawn on FerroUI, with a definitions area and an operations area
(`docs/architecture.md` section 12). Its site is `ferrotask.eu`; its hue is
emerald.

**Released.** v0.0.1 to v0.0.5 are out on the 0.0.x line, v0.0.5 on
2026-12-15, and v0.1.0 is the first stable release. `docs/architecture.md`
is the record every change cites; the milestones of its section 18 are the
build order ([[owner-work-style]]).

**The openEHR TP specifications are not a live standard.** PROC
Release-1.7.0 is RETIRED, the development line is PAUSED ("not recommended
for new implementations"), and the normative text is unchanged since
Release-1.6.0. TP is CC BY-ND 3.0 like every openEHR specification:
implementing it is permitted, publishing a modified copy is not, which is
why FerroTASK writes its own drafts and vendors any openEHR text verbatim.
The Specifications Editorial Committee (SEC) asked the Foundation Board to
move TP to CC0; `docs/architecture.md` section 2.2 records the decision
once published (issue #5).

**Family naming.** The README and the family site name FerroEHR and the
other products, as FerroFED does by the owner's ruling of 2026-10-01; the
standalone rule of FerroBRIDGE does not apply. Two things are always said
plainly: FerroTASK works against any openEHR CDR over ITS-REST, and no
sibling is a compile-time dependency beyond the published `openehr-*` and
`ferrohealth-*` crates.

**How to apply:** claim nothing about FerroTASK beyond this statement, the
architecture of record or a cited research finding. Mark what is not built
as planned.
