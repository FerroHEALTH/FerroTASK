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

## Container images (the end-to-end tests)

The container-backed tests start real servers behind the `FERROTASK_E2E`
gate. Every image is pinned by tag and by the digest of its image index,
because a tag can be re-pointed and a digest cannot; the digest is what the
container runtime resolves. The one place each pin is written in code is the
matching constant in `tools/ferrotask-testkit/src/containers.rs`, and the
testkit's `pins` test compares the two. PostgreSQL is the 19 line the
family runs (`docs/architecture.md` section 3), and the reference CDR is
FerroEHR's 6.0.0 line, the first that runs on PostgreSQL 19 and verifies its
database's certificate.

| Item | Pin | Repeated in |
|---|---|---|
| PostgreSQL test image | `postgres:19.0@sha256:4ea94de574c17f0372722806c949757050fbb1cd7648410fe45d6bba275cc00e` | `tools/ferrotask-testkit/src/containers.rs` |
| Reference CDR image | `ghcr.io/ferrohealth/ferroehr:6.0.0-rc7@sha256:f4933808c82d76dd6a5d2d7a1c52059735a3ba4f24511704ba734175f892186f` | `tools/ferrotask-testkit/src/containers.rs` |
| Reference CDR database image | `ghcr.io/ferrohealth/ferroehr-postgres:6.0.0-rc7@sha256:a95646fdb4f9f39e12617918793be71fb98dfe43ae1105402a99e6700c6458cd` | `tools/ferrotask-testkit/src/containers.rs` |

## Specification corpora

None is vendored yet. The architecture research decides which openEHR texts
FerroTASK implements and at which pins (`.claude/rules/spec-adherence.md`),
and each corpus then arrives as a row here, a fetch script under
`scripts/vendor/` and a tree under `docs/specs/` with its `PROVENANCE.md`
(`.claude/rules/vendored-inputs.md`).

| Item | Pin | Provenance |
|---|---|---|
