<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Vendored inputs: fetched by a committed script, verbatim, with provenance

FerroTASK vendors the specifications it implements under `docs/specs/`:
the openEHR PROC (Task Planning, the Task Planning Visual Modelling Language,
the Decision Language), CDS (GDL2) and LANG (the Expression Language) texts,
the ITS-REST OpenAPI documents, and the example corpora its tests read, each
tree with a `PROVENANCE.md`, at the pins of `docs/VERSIONS.md`
(`docs/architecture.md` sections 3 and 14). The EL grammar is not vendored:
it lives in `openehr-lang`, and FerroTASK records only its pin.

## Rules

- **Every vendored file is fetched by a committed script** under
  `scripts/vendor/` from the pin `docs/VERSIONS.md` records (a commit, an
  immutable publication or a checksum, never a moving tag or a `latest`
  URL), never copied by hand. The script refuses to write a tree whose
  digest (`scripts/lib/tree-digest.sh`, over the sha256 of every file)
  differs from the row's Tree sha256, and `scripts/checks/versions.sh`
  recomputes that digest on every run.
- **A correction is a patch, never an edit**: a zero-context `.patch` under
  `docs/specs/<corpus>/patches/`, applied only to an ignored build copy
  (`docs/architecture.md` section 14.1, owner decision 12). The vendor
  scripts keep `patches/` when they re-vendor, and the tree digest leaves it
  out.
- **Vendored files are verbatim**: never edited. This matters twice here,
  because every openEHR specification is CC BY-ND 3.0: an adapted copy is
  a licence breach as well as drift. A hand-edited file, a moved pin or a
  stale provenance fails the pull request (`scripts/checks/versions.sh`
  holds every tree to a `PROVENANCE.md` and a row of the pin matrix).
- **Every vendored tree carries a `PROVENANCE.md`**: the source, the pinned
  version, the date fetched, the licence, and how to refresh it. An openEHR
  specification corpus records the repository `LICENSE` statement, the
  document statement, the governance page statement, and CC BY-ND 3.0 as the
  governing one (`docs/architecture.md` section 2.2), which
  `scripts/checks/versions.sh` checks. Vendored
  material keeps its upstream terms (CC BY-ND 3.0 for the openEHR
  specifications, Task Planning included while it stays so,
  each example corpus's own licence).
- **A text whose licence forbids redistribution is cited, never vendored**,
  and the citation names the edition. Content that states no licence is
  never committed: its script fetches it at build time into an ignored
  directory with its provenance (owner decision 14).
- **No corpus reaches the server binary**: only tests, benches and the
  testkit read `docs/specs/` (`scripts/checks/corpus-isolation.sh`).
- **A new corpus** is a row in `docs/VERSIONS.md`, a fetch by the script and
  the citation that needs it, in one change.
- **Bumping a pin** is a deliberate change: rerun the script, read what
  changed against the citations in the code, and record the new version in
  `PROVENANCE.md` and `docs/VERSIONS.md`.
- **No patient data and no credential** ever enters the tree under any
  name.
