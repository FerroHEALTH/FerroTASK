<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Fuzz targets

`cargo fuzz` (libFuzzer) over the three readers that take text a deployer or
a caller controls before anything else does (#53). This crate sits outside
the workspace because cargo-fuzz needs a nightly toolchain for its sanitizer
flags; nothing built here ships.

| Target | Entry point | Seeds |
|---|---|---|
| `proc_definition` | `ferrotask_tp::read::read`, then `ferrotask_tp::rules::check` with no other definition or module loaded | `seeds/proc_definition/`: the PROC 2.0.0 draft's examples |
| `cds_module` | `ferrotask_cds::set::ModuleSet::load` with an empty load context (no trusted key, no served template, no loaded definition), so every load check runs | `seeds/cds_module/`: the CDS 3.0.0 draft's examples |
| `el_expression` | the engine's EL check (`ProcExpressions`) in a scope of context variables, against four declared types | `seeds/el_expression/`: every expression of the drafts' examples, and expressions over the target's scope |

A finding is a panic, an abort or a hang. A refusal is the reader doing its
job and is never a finding. Run one target locally for a minute:

```sh
mkdir -p fuzz/corpus/proc_definition && cp fuzz/seeds/proc_definition/* fuzz/corpus/proc_definition/
cargo +nightly fuzz run proc_definition fuzz/corpus/proc_definition -- -max_total_time=60
```

The scheduled lane is `.github/workflows/fuzz.yml`; a reproducing input is
uploaded as a run artifact and becomes a `Bug` issue with the input attached,
fixed at its root with a regression test.
