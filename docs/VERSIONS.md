<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Pinned version matrix

This file is the single source of truth for every version pin in FerroTASK.
When it and a file that repeats a pin disagree, that is drift. Fix the
disagreement; never let either side win silently.
`scripts/checks/versions.sh` reads the toolchain rows back against
`rust-toolchain.toml`, the root `Cargo.toml` and `rustfmt.toml` once each
exists, every tool row against the files its "Repeated in" cell names, and
every vendored tree under `docs/specs/` against a row of the corpus table.

No specification governs this file; it is FerroTASK's own design.

## Toolchain

The toolchain the FerroHEALTH products build with: the newest stable Rust,
and the minimum supported version one minor below it. FerroTASK has no Cargo
workspace yet; the files that repeat these pins land with it, after the
architecture study.

| Item | Pin | Repeated in |
|---|---|---|
| Rust toolchain | `1.99.1` | `rust-toolchain.toml`, once the workspace lands |
| Minimum supported Rust version | `1.98` | `Cargo.toml` `[workspace.package] rust-version`, once the workspace lands |
| Edition | `2024` | `Cargo.toml` `[workspace.package] edition`, `rustfmt.toml`, once the workspace lands |

## CI tools

The linters the `lint` job of `.github/workflows/ci.yml` installs or runs.
actionlint runs from its official image, pinned by tag and digest; zizmor
and shellcheck come through `taiki-e/install-action`, which checks each
download against its manifest. The workflow actions themselves are pinned by
commit digest in each workflow and moved by Dependabot.

| Item | Pin | Repeated in |
|---|---|---|
| actionlint | `1.7.12` | `.github/workflows/ci.yml` |
| shellcheck | `0.11.0` | `.github/workflows/ci.yml` |
| zizmor | `1.33.1` | `.github/workflows/ci.yml` |

## Specification corpora

None is vendored yet. The architecture research decides which openEHR texts
FerroTASK implements and at which pins (`.claude/rules/spec-adherence.md`),
and each corpus then arrives as a row here, a fetch script under
`scripts/vendor/` and a tree under `docs/specs/` with its `PROVENANCE.md`
(`.claude/rules/vendored-inputs.md`).

| Item | Pin | Provenance |
|---|---|---|
