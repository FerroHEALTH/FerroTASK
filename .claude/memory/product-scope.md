---
name: product-scope
description: "What FerroTASK is (openEHR Task Planning and GDL2 over an openEHR CDR, with a viewer), that it is in its design phase with docs/architecture.md as the research output, and the RETIRED and PAUSED status and CC BY-ND 3.0 licence of the Task Planning specifications"
metadata:
  type: project
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

FerroTASK is a pure-Rust task planning and decision support server for
openEHR. It executes task plans written to the openEHR Task Planning (TP)
specification of the PROC component, evaluates the rules in them with the
Decision Language, and evaluates guidelines written in GDL2 of the CDS
component. Both read the patient's data by archetype and template path, so
FerroTASK reads from and commits to an openEHR CDR over ITS-REST and holds
no clinical record of its own. A server-drawn viewer on FerroUI is planned
beside the server. Its site is `ferrotask.eu`; its hue is emerald.

**Design phase.** On 2026-12-09 the repository holds its licence, brand,
tracker and working discipline, and no Rust. `docs/architecture.md` is the
output of the architecture research issue, and the Cargo workspace lands
only after it, through its own filed issues ([[owner-work-style]]).

**The TP specifications are not a live standard.** PROC Release-1.7.0 is
RETIRED, the development line is PAUSED ("not recommended for new
implementations"), and the normative text is unchanged since
Release-1.6.0. TP is CC BY-ND 3.0 like every openEHR specification:
implementing it is permitted, publishing a modified copy is not, so a
vendored copy stays verbatim. The Specifications Editorial Committee (SEC)
asked the Foundation Board to move TP to CC0; the consultation ran from 26
October to 25 November 2026 and the CIC Board decides in December 2026. The
README's Specification status section records the decision once published
(issue #5).

**Family naming.** The README and the family site name FerroEHR and the
other products, as FerroFED does by the owner's ruling of 2026-10-01; the
standalone rule of FerroBRIDGE does not apply. Two things are always said
plainly: FerroTASK works against any openEHR CDR over ITS-REST, and no
sibling is a compile-time dependency beyond the published `openehr-*` and
`ferrohealth-*` crates.

**How to apply:** claim nothing about FerroTASK beyond this statement, the
architecture of record once it exists, or a cited research finding. Mark
what is not built as planned.
