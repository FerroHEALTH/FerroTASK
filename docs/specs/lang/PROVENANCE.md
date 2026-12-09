<!-- This file describes vendored third-party material; the bytes beside it
     keep their upstream licence, not the licence of this repository. -->

# Provenance: openEHR LANG, the Expression Language (development)

Vendored verbatim by `scripts/vendor/lang.sh`
(.claude/rules/vendored-inputs.md). Never edit a file here: a correction is a
patch under `patches/` in this directory (docs/architecture.md section
14.1), applied only to an ignored build copy, and a new pin is a change of
the `openEHR LANG (EL)` row of docs/VERSIONS.md and a re-run of the script.

- Source: <https://github.com/openEHR/specifications-LANG>
- Pin: commit `46406fe57c606aba7c0c7a9fd60a31bc7749c175`
- Fetched: 2026-12-09
- Layout: the upstream paths, unchanged
- Files: 22 besides this one and `patches/`
- Tree digest (sha256 over the sorted per-file `sha256  ./path` listing,
  this file and `patches/` excluded), which docs/VERSIONS.md records and
  `scripts/checks/versions.sh` checks on every run: `d401a988d5d61c08983d3e4e3126b6832ddfd62110a803156adf9fe546a26057`

## Licence and status

- Repository LICENSE statement: Creative Commons Attribution-ShareAlike 3.0 Unported (CC BY-SA 3.0). The file is vendored here as `LICENSE`.
- Document statement: the rendered EL document says "Creative Commons Attribution-NoDerivs 3.0 Unported" in its front matter.
- Governance page statement: <https://openehr.org/governance/> ("What's
  covered") puts the specifications under the Creative Commons
  Attribution-NoDerivs 3.0 Unported licence (CC BY-ND 3.0) and the
  computable artefacts (UML, XSD, JSON, BMM) under CC BY-SA 3.0.
- Governing statement: CC BY-ND 3.0, the stricter of the statements, governs
  the text (docs/architecture.md section 2.2; upstream report 12, issue #110). Using
  the text to implement it is permitted; publishing a modified copy is not,
  so these files stay verbatim and a correction is a patch applied only to
  an unpublished build copy.
- Status: the EL document is DEVELOPMENT, which the script checks. No
  released EL text exists: LANG Release-1.0.0 predates EL.
- Not for modification: FerroTASK cites this text and never edits or
  republishes it. Every correction it needs is an errata entry and, where the
  text is wrong, a patch under `patches/` applied to an ignored build copy
  that is never committed or published.

## What it is

The Expression Language, the language of Task Planning conditions
(TP section 5.2), which FerroTASK parses through `openehr-lang`
(docs/architecture.md section 5.1). The syntax appendix includes
`ElLexer.g4` and `ElParser.g4` of openEHR-antlr4 by reference; FerroTASK
vendors no grammar, and the commit `openehr-lang` parses is the "EL
grammar" row of docs/VERSIONS.md. Read by the citations of the TP condition
evaluation.

## Files

| File | sha256 |
|---|---|
| `LICENSE` | `3f941b3b89cf7b8370ceb83cc76d2120d471b58735d8ca60238a751a48d7f72f` |
| `README.md` | `20e26747177a9c90049476f149340b9c8f1ac3f2a05011e2590a3d917a319b64` |
| `docs/EL.html` | `daadaf14c53a82e82d99dd075f57a3df78cb2699faf44ae4a61ed420011868fb` |
| `docs/EL/diagrams/EL_design_structure-explicit.svg` | `9d581988e3561362fba83b980aed1d7815741d2de37240ba239fac3c7e3ca7cd` |
| `docs/EL/diagrams/EL_design_structure-explicit.xml` | `dfd0f3fc9da549cc8816d11621a00f540f05a647139948bef7c47bae91d3ce86` |
| `docs/EL/diagrams/EL_design_structure-implicit.svg` | `40ae72b8d30b1496bb89fe358f8e328887ad1a0d5b3ca79c2ad5ba8c4945a216` |
| `docs/EL/diagrams/EL_design_structure-implicit.xml` | `7068ebd25fb2b153940014191e4cb353ce253fcf5acddf27934c9e2241fc6d0f` |
| `docs/EL/diagrams/EL_language_structure.svg` | `40c026cf0efe4c49c241a9c69e14c8dd25edc62635db8821a74bb46afbb6207e` |
| `docs/EL/diagrams/EL_language_structure.xml` | `a213c84566c4d0ec1f98809bae2110b7b5d1d00aba2cc9fef71c2900e9f2c3a2` |
| `docs/EL/diagrams/data_binding_taxonomy.svg` | `311a5ecb3cfc18707a888b2ed6955dc4a614a02e9ed59404833f03223ff4f09d` |
| `docs/EL/diagrams/data_binding_taxonomy.xml` | `c4aa4bf98bd666915470648b1d7fe172443f6cec491466f94f2047dc2401009a` |
| `docs/EL/manifest_vars.adoc` | `2b6f4665cd0f711947c0db133dfd3c90243c364917af0443c8665c00c7e1e0d5` |
| `docs/EL/master.adoc` | `4f7a12bc82101f48102d834140f8ffb82279223a1135f27a7305760262fc10cd` |
| `docs/EL/master00-amendment_record.adoc` | `c08598e36927b7cd12d57b707ce44cdde6ffb6660f5f203dfbb12b09053e8ebc` |
| `docs/EL/master01-preface.adoc` | `53adc67b601b5121293877636735b435365c9060f704968f4ca6429807a49459` |
| `docs/EL/master02-overview.adoc` | `4e819e7e1debe67a2b6980ea5bda19ade82727a997f4d5fdcd9e703bd34c52df` |
| `docs/EL/master03-basics.adoc` | `a6e1f4223753ac3d0840c8caa7121387cf119d788f7c9e8167fb3993c5e04c32` |
| `docs/EL/master04-terminal_entities.adoc` | `cfb94ff5f4d46ed1547cc200010943cac750c2e55650fbfba0ae64763820d1bd` |
| `docs/EL/master05-expressions.adoc` | `be1073580a89e3eeb36c8cb2952f92b98d2db6dd8137bfa96cbf3f4c5b45aa81` |
| `docs/EL/master06-decision_tables.adoc` | `9025ab2afcf52a7a71c1d5dab8433ce46e631c8e92f443c73a412f34bda2ecc3` |
| `docs/EL/masterAppA-syntax.adoc` | `d8862566edd6b90b9821d4fbb78b0ee258bd53c43a45189221475f8d30ed887f` |
| `manifest.json` | `70aa34e07bd3236adbb913b4cd5e4aa397fe8b5de4b946a423ab8676b571342f` |
