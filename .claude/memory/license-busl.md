---
name: license-busl
description: "FerroTASK is under the Business Source License 1.1 on the FerroHEALTH terms, Cadasto B.V. the Licensor, Apache 2.0 the Change License four years after each version; the family's published library crates moved to MIT OR Apache-2.0 on 2026-12-12, which does not name FerroTASK's unpublished crates; every first-party file carries the SPDX header"
metadata:
  type: project
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

FerroTASK's own code and text are under the Business Source License 1.1, the
terms every FerroHEALTH product uses. Cadasto B.V. is the Licensor and
handles the business side (info@cadasto.com); the maintainer handles the
technical side.

The owner decided on 2026-12-12 that the family's published library crates
move to the dual licence MIT OR Apache-2.0 from their next version: every
`openehr-*` crate of FerroEHR (FerroHEALTH/FerroEHR#7539; `openehr-term` is
`(MIT OR Apache-2.0) AND CC-BY-SA-3.0` for its terminology data), the
FerroBRIDGE crates (FerroHEALTH/FerroBRIDGE#2768), FerroAUDIT's `ihe-atna`
and `ehds-logging` from 0.48.1, and FerroPIX's `ihe-iti` and
`nl-generic-functions` from 0.42.1 (FerroPIX's memory also names FerroTERM).
Versions published before keep their published licence. The servers, the
consoles, the tools and the `ferrohealth-*` platform crates of FerroSYS,
FerroSMART and FerroUI stay BUSL-1.1. Each open crate packages
`LICENSE-MIT` and `LICENSE-APACHE` and its files carry
`SPDX-License-Identifier: MIT OR Apache-2.0`.

The decision does not name FerroTASK. Its library crates (`ferrotask-tp`,
`-cds`, `-cds-hooks`, `-engine`, `-operator-api` and the rest) are
unpublished at 0.0.0 and BUSL-1.1, and whether they follow the family form
when first published is an owner call, not settled here.

**How to apply:**

- Every first-party file carries `SPDX-FileCopyrightText: Cadasto B.V.` and
  `SPDX-License-Identifier: BUSL-1.1` in its header;
  `scripts/checks/versions.sh` fails on a missing header or another claim.
- `LICENSE` is the one file naming Apache 2.0 as a licence of its own, as the
  Change License.
- Vendored material keeps its upstream terms, recorded in each
  `PROVENANCE.md`; `deny.toml` admits the dependency licences.
- A contribution is licensed under the same terms (CONTRIBUTING.md §
  Licensing of contributions); opening the pull request accepts them.
- The brand assets under `assets/brand/` are part of the Licensed Work.
- The exception (owner, 2026-12-13): the specification drafts under
  `docs/drafts/` take openEHR's own specification licences so the community
  can adopt them, CC BY-ND 3.0 for the text (`CC-BY-ND-3.0` in an `.adoc` or
  `.md` header) and CC BY-SA 3.0 for the schemas and examples (`CC-BY-SA-3.0`;
  a draft schema names it in its `schema_description`). `versions.sh` holds
  `docs/drafts/` to exactly these and everything else to BUSL-1.1. Product
  rules (governance, grants, deployments) stay out of the drafts, in
  FerroTASK's BUSL governance profile.
