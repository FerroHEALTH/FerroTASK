<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Fuzz targets

`cargo fuzz` (libFuzzer) over the two parsers of `ferrotask-gdl2` that read
text an author controls before anything else does (#53). This crate sits
outside the workspace because cargo-fuzz needs a nightly toolchain for its
sanitizer flags; nothing built here ships.

| Target | Entry point | Seeds |
|---|---|---|
| `gdl2_reader` | `read::read_guideline` | every `*.gdl2.json` guideline of the vendored corpora |
| `gdl2_expression` | `parse_condition`, `parse_predicate`, `parse_assignment` and `parse_action`, each tree printed and read again | every expression string of those guidelines, one per file |

A finding is a panic, an abort, a hang, or a tree that does not read back the
same after printing. A refusal is the parser doing its job and is never a
finding. The seeds are taken from `docs/specs/` when the run starts, so no
corpus file is copied into this tree. Run one target locally for a minute:

```sh
fuzz/seed.sh gdl2_expression
cargo +nightly fuzz run gdl2_expression fuzz/corpus/gdl2_expression -- -max_total_time=60
```

The scheduled lane is `.github/workflows/fuzz.yml`; a reproducing input is
uploaded as a run artifact and becomes a `Bug` issue with the input attached.
