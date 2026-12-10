<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: FerroEHR PROC BMM (FerroHEALTH-authored, unofficial)

Vendored verbatim by `scripts/vendor/proc-bmm.sh`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under `patches/` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the `FerroEHR PROC BMM` row of docs/VERSIONS.md and a re-run of the script.

- Source: <https://github.com/FerroHEALTH/FerroEHR>
- Pin: commit `f9d3f5ffc97ffaaee47aec9fcf736d3c24918562`
- Fetched: 2026-12-10
- Layout: the upstream paths, unchanged
- Files: 3 besides this one and `patches/`
- Tree digest (sha256 over the sorted per-file `sha256  ./path` listing,
  this file and `patches/` excluded), which docs/VERSIONS.md records and
  `scripts/checks/versions.sh` checks on every run: `c1976aba4d666da5dc5182965129bac242635c652f70e15b03da74cabacd6846`

## Licence and status

- Licence: the Business Source License 1.1 of FerroHEALTH/FerroEHR, in the
  repository's `LICENSE`, vendored here verbatim; Cadasto B.V. is the
  Licensor of FerroEHR and of this repository.
- Unofficial: FerroHEALTH wrote the schema from the class tables of PROC
  Release-1.7.0 with FerroTASK's spec-text patches applied; openEHR publishes
  no BMM for PROC and reviewed none of it. It carries the model's structure
  and section references, and no specification prose.

## What it is

The P_BMM 2.4 schema of PROC Release-1.7.0 Task Planning that FerroEHR's
`openehr-codegen` generates the `openehr-proc` crate from, with the
schema's own `PROVENANCE.md` and its list of modelling choices. The commit
is the one the pinned `openehr-proc` release names in its
`.cargo_vcs_info.json`. Read by the TP diff test of `crates/ferrotask-tp`
(docs/architecture.md section 4.1).

## Files

| File | sha256 |
|---|---|
| `LICENSE` | `868dad37126be99dcd6c2f7b358a7aec0f7070465933f7c1c11c51aa87a912f8` |
| `tools/openehr-codegen/authored/bmm/PROVENANCE.md` | `b9899121d49c939219d5e1e3a8953452acc218d044f19717dab22f8d4ab9870b` |
| `tools/openehr-codegen/authored/bmm/openehr_proc_1.7.0.bmm.json` | `79b405eef84d8fa3c64c8d2120cac2bbd390a0b1dfd2384c2e0574ac4cf6ecfc` |
