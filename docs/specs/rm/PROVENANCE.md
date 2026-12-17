<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: openEHR RM, the computable schema rm 1.2.0 (development)

Vendored verbatim by `scripts/vendor/rm.sh`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under `patches/` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the `openEHR RM (BMM)` row of docs/VERSIONS.md and a re-run of the script.

- Source: <https://github.com/openEHR/specifications-RM>
- Pin: commit `86bdc8c0bdf80e840a8a8e67a93c1c2b63680bb3`
- Fetched: 2026-12-17
- Layout: the upstream paths, unchanged
- Files: 2 besides this one and `patches/`
- Tree digest (sha256 over the sorted per-file `sha256  ./path` listing,
  this file and `patches/` excluded), which docs/VERSIONS.md records and
  `scripts/checks/versions.sh` checks on every run: `086c7b926f74c84655402a24f6eaafa524420bba2f2b6daf0ebf9092f4b91fa4`

## Licence and status

- Repository LICENSE statement: Creative Commons Attribution-ShareAlike 3.0 Unported (CC BY-SA 3.0). The file is vendored here as `LICENSE`.
- Document statement: the P_BMM schema states no licence of its own, so the repository LICENSE and the governance page govern it.
- Governance page statement: <https://openehr.org/governance/> ("What's
  covered") puts the specifications under the Creative Commons
  Attribution-NoDerivs 3.0 Unported licence (CC BY-ND 3.0) and the
  computable artefacts (UML, XSD, JSON, BMM) under CC BY-SA 3.0.
- Governing statement: CC BY-ND 3.0, the stricter of the statements, governs
  the text (docs/architecture.md section 2.2; upstream report 2, issue #110). Using
  the text to implement it is permitted; publishing a modified copy is not,
  so these files stay verbatim and a correction is a patch applied only to
  an unpublished build copy.
- Status: the schema says `schema_lifecycle_state` "stable"; the drafts pin
  RM at a development commit, so the commit above and the sha256 of each file
  below are what identify these bytes.
- Not for modification: FerroTASK reads this schema and never edits or
  republishes it. Every correction it needs is an errata entry and, where the
  schema is wrong, a patch under `patches/` applied to an ignored build copy
  that is never committed or published.

## What it is

The P_BMM schema `openehr_rm_1.2.0` that the PROC 2.0.0 and CDS
3.0.0 drafts' schemas include (PROC 2.0.0 draft, "Base versions"; CDS
3.0.0 draft master01, "Base versions"). It defines `LOCATABLE`, which
`TASK_PLAN` and `PLAN_ITEM` inherit, the data types, `PARTY_PROXY`,
`ENTRY` and `COMPOSITION`. Read only by the console's authoring coverage
test, which holds the forms to every RM member a definition can hold.

## Files

| File | sha256 |
|---|---|
| `LICENSE` | `3f941b3b89cf7b8370ceb83cc76d2120d471b58735d8ca60238a751a48d7f72f` |
| `computable/BMM/openehr_rm_1.2.0.bmm.json` | `61c1b8dd0bccc70203116fe71aa5b7b9c5ee1dd7aae8d482973b8beb4199e598` |
