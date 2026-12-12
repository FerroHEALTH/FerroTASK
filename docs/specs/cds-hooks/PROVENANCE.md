<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: HL7 CDS Hooks 2.0.1

Vendored verbatim by `scripts/vendor/cds-hooks.sh`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under `patches/` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the `HL7 CDS Hooks` row of docs/VERSIONS.md and a re-run of the script.

- Source: <https://github.com/HL7/cds-hooks>
- Pin: tag `v2.0.1`, verified to resolve to commit `9eb3da2ae1c06d96f67e4c290d98a3514cfb7d93`
- Fetched: 2026-12-12
- Layout: the upstream paths, unchanged
- Files: 2 besides this one and `patches/`
- Tree digest (sha256 over the sorted per-file `sha256  ./path` listing,
  this file and `patches/` excluded), which docs/VERSIONS.md records and
  `scripts/checks/versions.sh` checks on every run: `3057b60a2dc5614a46a6e6f06c0ed98e76d2b1647d6ace506ea9142f5bdc6f8a`

## Licence and status

- Document statement: the page's Intellectual Property Statements say "The
  specification is licensed under a Creative Commons Attribution 4.0
  International License." (<https://creativecommons.org/licenses/by/4.0/legalcode>),
  which the script checks. The files are redistributed unmodified, with that
  statement.
- Status: STU2 Release, Technical Correction 1, which HL7 publishes as the
  package `hl7.fhir.uv.cds-hooks` 2.0.1 at <https://cds-hooks.hl7.org/STU2/>;
  the publication request names version 2.0.1, which the script checks.

## What it is

The CDS Hooks specification FerroTASK's CDS Service answers
(docs/architecture.md section 11.2): Discovery, Calling a CDS Service, the
CDS Service Response with its Card, Suggestion, Link and Coding, Feedback,
and Trusting CDS Clients. Read by the citations of `ferrotask-cds-hooks`
and the server's `hooks` module.

## Files

| File | sha256 |
|---|---|
| `input/pagecontent/index.md` | `4198238e27403901635bd6bdfac6d26ee67dce514a99ae57bf7596d9402e21b3` |
| `publication-request.json` | `75930fb86d45934ec6be89037a83b18c62c840b1eff67657508eb5a4b37f410c` |
