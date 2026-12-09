<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Vendored inputs: fetched by a committed script, verbatim, with provenance

FerroTASK will vendor the specifications it implements under `docs/specs/`:
the openEHR PROC (Task Planning, the Task Planning Visual Modelling Language,
the Decision Language) and CDS (GDL2) texts, the ITS-REST OpenAPI documents,
and any example corpus a test reads, each tree with a `PROVENANCE.md`. The
architecture research decides which corpora and at which pins; none is
vendored yet.

## Rules

- **Every vendored file is fetched by a committed script** under
  `scripts/vendor/` from the pin `docs/VERSIONS.md` records (a commit, an
  immutable publication or a checksum, never a moving tag or a `latest`
  URL), never copied by hand.
- **Vendored files are verbatim**: never edited. This matters twice here,
  because every openEHR specification is CC BY-ND 3.0: an adapted copy is
  a licence breach as well as drift. A hand-edited file, a moved pin or a
  stale provenance fails the pull request (`scripts/checks/versions.sh`
  holds every tree to a `PROVENANCE.md` and a row of the pin matrix).
- **Every vendored tree carries a `PROVENANCE.md`**: the source, the pinned
  version, the date fetched, the licence, and how to refresh it. Vendored
  material keeps its upstream terms (CC BY-ND 3.0 for the openEHR
  specifications, Task Planning included while it stays so,
  each example corpus's own licence).
- **A text whose licence forbids redistribution is cited, never vendored**,
  and the citation names the edition.
- **A new corpus** is a row in `docs/VERSIONS.md`, a fetch by the script and
  the citation that needs it, in one change.
- **Bumping a pin** is a deliberate change: rerun the script, read what
  changed against the citations in the code, and record the new version in
  `PROVENANCE.md` and `docs/VERSIONS.md`.
- **No patient data and no credential** ever enters the tree under any
  name.
