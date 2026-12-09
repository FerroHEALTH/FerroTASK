<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: openEHR ITS-REST, Release-1.1.0

Vendored verbatim by `scripts/vendor/its-rest.sh`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under `patches/` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the `openEHR ITS-REST` row of docs/VERSIONS.md and a re-run of the script.

- Source: <https://github.com/openEHR/specifications-ITS-REST>
- Pin: tag `Release-1.1.0`, verified to resolve to commit `24058992d5fa96e8dfbd855d9c133f328387fc09`
- Fetched: 2026-12-09
- Layout: the upstream paths, unchanged
- Files: 27 besides this one and `patches/`
- Tree digest (sha256 over the sorted per-file `sha256  ./path` listing,
  this file and `patches/` excluded), which docs/VERSIONS.md records and
  `scripts/checks/versions.sh` checks on every run: `47c0ec92d9a6537876bd999f42448336e86b8b5e2f3e1d63a01f2016a1563a69`

## Licence and status

- Repository LICENSE statement: the Apache License, Version 2.0. The file is vendored here as `LICENSE`.
- Document statement: each OpenAPI document declares `info.license` "Creative Commons Attribution-NoDerivs 3.0 Unported", which the script checks.
- Governance page statement: <https://openehr.org/governance/> ("What's
  covered") puts the specifications under the Creative Commons
  Attribution-NoDerivs 3.0 Unported licence (CC BY-ND 3.0) and the
  computable artefacts (UML, XSD, JSON, BMM) under CC BY-SA 3.0.
- Governing statement: CC BY-ND 3.0, the stricter of the statements, governs
  the text (docs/architecture.md section 2.2; upstream report 12, issue #110). Using
  the text to implement it is permitted; publishing a modified copy is not,
  so these files stay verbatim and a correction is a patch applied only to
  an unpublished build copy.
- Status: the five OpenAPI documents (Overview, System, EHR, Query and
  Definition) are `x-status: STABLE`, which the script checks. Each says
  `info.version: latest`, so the commit above and the sha256 of each file
  below are what identify these bytes.
- Not for modification: FerroTASK implements this text and never edits or
  republishes it. Every correction it needs is an errata entry and, where the
  text is wrong, a patch under `patches/` applied to an ignored build copy
  that is never committed or published.

## What it is

The openEHR REST API FerroTASK reads the patient's data over and
commits its results through, as a client of the CDR (docs/architecture.md
section 9.1), through the generated ITS-REST 1.1.0 client of `openehr-its`.
The Simplified Formats and Simplified Data Template sub-specifications define
the FLAT and Web Template forms of the composition seam (section 9.4). Read
by the citations of the CDR port.

## Files

| File | sha256 |
|---|---|
| `LICENSE` | `c71d239df91726fc519c6eb72d318ec65820627232b2f796219e87dcf35d0ab4` |
| `README.adoc` | `fa7708b2d3e1593cfab50a869509170dd93fb7339332c01fb439712d1461360d` |
| `computable/OAS/definition-codegen.openapi.yaml` | `6c30fe7552ee7fea57ae97e00137f863a0b28a733c27dc4ed97c5ea9bacae930` |
| `computable/OAS/ehr-codegen.openapi.yaml` | `a0e37a217524c5a2c6351d128041c88d1c137fcde106badda05dde8c0269cd5c` |
| `computable/OAS/overview-codegen.openapi.yaml` | `67761b4b06d6439a146ae04857520dad4bf1bacf448380d265dfff282a7788b9` |
| `computable/OAS/query-codegen.openapi.yaml` | `d92e82c9cd6c9c8f6543ea425ea88b11e2fd0b133a1003347d470625d1d19bec` |
| `computable/OAS/system-codegen.openapi.yaml` | `82c8a6583d833da395f7add0961c27f3796c32a55256a01b54e541ad232d4213` |
| `docs/definition.html` | `1866c1d42d62479027884ab30b7d6a127c58461a7f0d52d0c69ba11875ef60b7` |
| `docs/ehr.html` | `2b0b2b7e1c44d5dd910ac445b6bceb02aeb76e3dc7396d459e1e8e31a65e78ee` |
| `docs/overview.html` | `dc7634007fa7925da50e255278c95fb632078af5add73e54f4c481647300c1be` |
| `docs/query.html` | `45d81df2fed11c51522b718d522ad98268cbb46298ad472aa430c9e0a4c99c4c` |
| `docs/simplified_data_template.html` | `de27483cd8c17ace022ac3ac9d97e9a24abded49349d86d77e74af5cd340dc8c` |
| `docs/simplified_data_template/manifest_vars.adoc` | `ce57e6dc7b29a182074f2045ead7197eb2b4b048438cd29cb43266f314686561` |
| `docs/simplified_data_template/master.adoc` | `0b590f86097ae634f05db56bf50814ff2a87cfc7a7118e78ae34e2980f9ba9a1` |
| `docs/simplified_data_template/master00-amendment_record.adoc` | `96f160d1caa4cf0616c0f53114468801c938f86afa0803654350edc95cbed93c` |
| `docs/simplified_data_template/master01-preface.adoc` | `c6dec3b4a1145e84220deebca33adecb322fd1342783e349ce30a1c5a804f0c0` |
| `docs/simplified_formats.html` | `3c26278e759a5c084bf3a068bdc71753ca9593de597f8d84fa8a92cb21b33c06` |
| `docs/simplified_formats/manifest_vars.adoc` | `f4403c6716277ade525a825486b8a0367d9706ce19a446cd23f002d57f946092` |
| `docs/simplified_formats/master.adoc` | `235148db43f7ac6355c5b59695b86a79c1b7b65cabd08d3850d7c35e03ef9906` |
| `docs/simplified_formats/master00-amendment_record.adoc` | `cecfc0a6cc6d2742cf8a79bd30eb82a30c7634328f2a540af1fd6302985396e9` |
| `docs/simplified_formats/master01-preface.adoc` | `fc448f5dd1b00642d99ee25fe2688a7b4c0f01f96cb10df6ce7f9feac663de66` |
| `docs/simplified_formats/master02-overview.adoc` | `335f4456857102dfab55114611f2b5b5b59b461feda9e9362dd1a81c92117dfb` |
| `docs/simplified_formats/master03-design_rationale.adoc` | `d53b17e711f12af6df03e25b2c9438fea7a790d77d132a48a07ed648afdd0a49` |
| `docs/simplified_formats/master04-basic_concepts.adoc` | `fed39484b2c6ea95343967e79dd4d3b4abad980a77a202ed948eaf7e1631c34e` |
| `docs/simplified_formats/master05-rm_mapping.adoc` | `dffa4f155685b9b18d165a433b1db0def65384111ce8b2429386a97076b31142` |
| `docs/simplified_formats/master06-context_information.adoc` | `2d64c8cf6bf76e75b72739b61d56b33f61c664a03d8d9bf16492341e11688101` |
| `docs/system.html` | `ddf9ca1f5da9e52209da2e56cd02ecdc2b04488da55f6a67b66a7a23205f3b94` |
