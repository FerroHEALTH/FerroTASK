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
and the minimum supported version one minor below it.

| Item | Pin | Repeated in |
|---|---|---|
| Rust toolchain | `1.99.1` | `rust-toolchain.toml` |
| Minimum supported Rust version | `1.98` | `Cargo.toml` `[workspace.package] rust-version` |
| Edition | `2024` | `Cargo.toml` `[workspace.package] edition`, `rustfmt.toml` |

## CI tools

The linters the `lint` job of `.github/workflows/ci.yml` installs or runs,
and the cargo tools of the Rust tier and the coverage run of
`.github/workflows/sonar.yml`. actionlint runs from its official image,
pinned by tag and digest; the others come through `taiki-e/install-action`,
which checks each download against its manifest, with no fallback to a
build from source. The workflow actions themselves are pinned by
commit digest in each workflow and moved by Dependabot.

| Item | Pin | Repeated in |
|---|---|---|
| actionlint | `1.7.12` | `.github/workflows/ci.yml` |
| shellcheck | `0.11.0` | `.github/workflows/ci.yml` |
| zizmor | `1.33.1` | `.github/workflows/ci.yml` |
| cargo-nextest | `0.9.152` | `.github/workflows/ci.yml`, `.github/workflows/sonar.yml` |
| cargo-deny | `0.22.2` | `.github/workflows/ci.yml` |
| cargo-llvm-cov | `0.9.2` | `.github/workflows/sonar.yml` |

## Specification corpora

None is vendored yet. The architecture research decides which openEHR texts
FerroTASK implements and at which pins (`.claude/rules/spec-adherence.md`),
and each corpus then arrives as a row here, a fetch script under
`scripts/vendor/` and a tree under `docs/specs/` with its `PROVENANCE.md`
(`.claude/rules/vendored-inputs.md`).

| Item | Pin | Provenance |
|---|---|---|
