<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Pinned version matrix

This file is the single source of truth for every version pin in FerroTASK.
When it and a file that repeats a pin disagree, that is drift. Fix the
disagreement; never let either side win silently.
`scripts/checks/versions.sh` reads the toolchain rows back against
`rust-toolchain.toml`, the root `Cargo.toml` and `rustfmt.toml` once each
exists, every row it lists against the files its "Repeated in" cell names,
every vendored tree under `docs/specs/` against its row and tree digest in
the corpus table, and the family crates against the root `Cargo.toml` once
it exists.

No specification governs this file; it is FerroTASK's own design.

## Toolchain

The toolchain the FerroHEALTH products build with: the newest stable Rust,
and the minimum supported version one minor below it.

| Item | Pin | Repeated in |
|---|---|---|
| Rust toolchain | `1.100.1` | `rust-toolchain.toml` |
| Minimum supported Rust version | `1.99` | `Cargo.toml` `[workspace.package] rust-version` |
| Edition | `2024` | `Cargo.toml` `[workspace.package] edition`, `rustfmt.toml` |

## CI tools

The linters the `lint` job of `.github/workflows/ci.yml` installs or runs,
and the cargo tools of the Rust tier and the coverage run of
`.github/workflows/sonar.yml`. actionlint runs from the GHCR mirror of its
official image (the container images section below), pinned by tag and
digest. cargo-fuzz, which no `taiki-e/install-action` manifest lists, is
built by `cargo install --locked` at its pin, checked against the crates.io
index checksum; the others come through `taiki-e/install-action`, which
checks each download against its manifest, with no fallback to a build from
source. The workflow actions themselves are pinned by
commit digest in each workflow and moved by Dependabot.

| Item | Pin | Repeated in |
|---|---|---|
| actionlint | `1.7.12` | `.github/workflows/ci.yml` |
| actionlint image | `ghcr.io/ferrohealth/mirror/rhysd/actionlint:1.7.12@sha256:b1934ee5f1c509618f2508e6eb47ee0d3520686341fec936f3b79331f9315667` | `.github/workflows/ci.yml` |
| shellcheck | `0.12.0` | `.github/workflows/ci.yml` |
| zizmor | `1.33.1` | `.github/workflows/ci.yml` |
| cargo-nextest | `0.9.152` | `.github/workflows/ci.yml`, `.github/workflows/sonar.yml` |
| cargo-deny | `0.22.3` | `.github/workflows/ci.yml` |
| cargo-llvm-cov | `0.9.4` | `.github/workflows/sonar.yml` |
| cargo-fuzz | `0.13.2` | `.github/workflows/fuzz.yml` |
| cargo-semver-checks | `0.52.0` | read by `scripts/checks/semver.sh --pin` for the `guards` job of `.github/workflows/ci.yml` |

The clone detector of `scripts/checks/duplication.sh` (#818) also runs on a
developer machine, so its pins live here and the guard reads them from this
table: the release, the official image of that release by digest, and the
sha256 of each release archive `scripts/checks/duplication.sh --install`
fetches into `target/tools/` for a machine with neither the binary on `PATH`
nor docker or podman. The guard refuses a binary that answers another
version. Bumping jscpd moves every row together, plus a fresh `--update` of
the count when the new release counts differently.

| Tool | Pin | Read by |
|---|---|---|
| `jscpd` | `5.4.2` (release v5.4.2 of github.com/kucherenko/jscpd, 2026-10-20) | `scripts/checks/duplication.sh` |
| `jscpd image` | `ghcr.io/kucherenko/jscpd:5.4.2@sha256:112bc771493f25ec412ebf61bef738dc1fbe80d3793090e6a5eeac827ef0ee79` | `scripts/checks/duplication.sh` (docker, podman) |
| `jscpd darwin-arm64` | `b51d22d7c7610d27d8fd022577021ff3266a10f13295a2e545a8b8e126133a88` (`jscpd-darwin-arm64.tar.gz`) | `scripts/checks/duplication.sh --install` |
| `jscpd darwin-x64` | `ae8d24aba2719df7682b1bb2c5021ab096116b8240c45fdae88654fc1ff36b17` (`jscpd-darwin-x64.tar.gz`) | `scripts/checks/duplication.sh --install` |
| `jscpd linux-x64` | `5f18a6b70b4210782fc3c401c780ba994a2777249cd44d97d6fa460f6fff4570` (`jscpd-linux-x64-musl.tar.gz`) | `scripts/checks/duplication.sh --install` |
| `jscpd linux-arm64` | `3635d652ae08ae10bfbc6821bfa8ac14080101f317fb5f45f4b590d5d32b9339` (`jscpd-linux-arm64-musl.tar.gz`) | `scripts/checks/duplication.sh --install` |

## The release lane

The tools the release lane installs (`docs/release.md`): Trivy from its
GitHub release, checked by the sha256 `scripts/release/install-trivy.sh`
pins for that version, and the others through `taiki-e/install-action`. The
container base image is pinned by the digest of its image index, and
Dependabot proposes its bumps.

| Item | Pin | Repeated in |
|---|---|---|
| Product version | `0.0.7` | root `Cargo.toml` `[workspace.package]` `version`, which `app/ferrotask-server` inherits, and the `ghcr.io/ferrohealth/ferrotask` tag default in `compose.yaml`; `scripts/release/plan.sh` holds the three to the tag |
| Trivy | `0.77.0` | `.github/workflows/release.yml`, `.github/workflows/scan-and-tag.yml`, `.github/workflows/image-scan.yml`, `scripts/release/install-trivy.sh` |
| syft | `1.57.2` | `.github/workflows/release-build.yml`, `.github/workflows/release-image.yml`, `.github/workflows/release-dry-run.yml` |
| cargo-auditable | `0.7.8` | `.github/workflows/release-build.yml`, `.github/workflows/release-dry-run.yml` |
| cargo-cyclonedx | `0.5.10` | `.github/workflows/release-build.yml`, `.github/workflows/release-dry-run.yml` |
| Container base image | `gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5` | `docker/Dockerfile`, `docker/console/Dockerfile` |
| Quickstart PostgreSQL image | `ghcr.io/ferrohealth/mirror/postgres:19.0@sha256:4ea94de574c17f0372722806c949757050fbb1cd7648410fe45d6bba275cc00e`, the GHCR mirror of `postgres:19.0` | `compose.yaml` |
| Quickstart authorization server image | `ghcr.io/ferrohealth/ferrosmart:0.13.0@sha256:848e5c42ba8134a89cb48c38ebf6d709147173caf4abea5a1331a4839354683b`, FerroSMART's published image, pulled from the family's own registry as the reference CDR database image is | `compose.yaml` |
| Quickstart login image | `quay.io/keycloak/keycloak:26.8.2@sha256:3879c623248408de29a5303178b5816c77e8dfef3890c361f8c0bbeaa979ba3b`, the Keycloak release and digest FerroSMART 0.13.0's `compose.keycloak.yaml` pins | `compose.yaml` |
| Quickstart audit record repository image | `ghcr.io/samply/blaze:1.10.0@sha256:4d6e55b357c71886b6e9baed6a8ed5ec1918f6ceee4e4f950659f223e69b92c9`, Blaze's published image from its own registry | `compose.yaml` |

## The console's screenshots

The console's screenshots (`app/ferrotask-console/tests/it/screenshots/`)
are taken in headless Chrome over the W3C WebDriver protocol, through
chromedriver, with the console's own HTTP client: the `thirtyfour` crate
turns on `serde_json`'s `preserve_order` across the workspace. The capture
runs in `.github/workflows/screenshots.yml` behind
`FERROTASK_SCREENSHOTS=1`, and the browser journeys in the `journeys` job of
`ci.yml` behind `FERROTASK_JOURNEYS=1`, never on a developer's machine.
`scripts/release/journey-tools.sh target/journey-tools` installs Chrome and
chromedriver as one Chrome for Testing release, so the browser and its
driver always match. It takes each download URL from the Chrome for Testing
JSON API and checks each zip against the SHA-256 below before it unpacks
it. Chrome for Testing publishes no SHA-256; the four digests are the ones
FerroHEALTH/FerroSMART pins for the same release.

| Item | Pin | Repeated in |
|---|---|---|
| Chrome for Testing | `157.0.8103.38` | `scripts/release/journey-tools.sh` |
| Chrome for Testing chrome-linux64.zip | `8cdeb344e9b2cefe59f4aea8d1d93d5d93054c03cde217665c16fc1f62e72a66` | `scripts/release/journey-tools.sh` |
| Chrome for Testing chrome-mac-arm64.zip | `3406b38b52b7d341d74450eb7b369be038c9fec9894c8b8a9e9e9f97333caf2f` | `scripts/release/journey-tools.sh` |
| Chrome for Testing chromedriver-linux64.zip | `329525fa0bf02be19794de1e9475772ef64695e0456f142888bd70df3147dc1e` | `scripts/release/journey-tools.sh` |
| Chrome for Testing chromedriver-mac-arm64.zip | `e59394fda6a05067362c225678e185e46e473cebea1593025deb2b2641b75688` | `scripts/release/journey-tools.sh` |

## Container images (the end-to-end tests)

The container-backed tests start real servers behind the `FERROTASK_E2E`
gate. Every image is pinned by tag and by the digest of its image index,
because a tag can be re-pointed and a digest cannot; the digest is what the
container runtime resolves. The one place each pin is written in code is the
matching constant in `tools/ferrotask-testkit/src/containers/mod.rs`, and the
testkit's `pins` test compares the two. PostgreSQL is the 19 line the
family runs by default (`docs/architecture.md` section 3), and CI's `e2e`
job runs the container suites once more on the 18 line, the oldest the
store runs on, through `FERROTASK_E2E_POSTGRES=18`. The reference CDR is
FerroEHR's 6.0.0 line, the first that runs on PostgreSQL 19 and verifies its
database's certificate. EHRbase is the second CDR the ITS-REST suites run
against, under `FERROTASK_E2E_CDR=ehrbase` in the informational `e2e-ehrbase.yml` lane, at its
newest release on the preconfigured PostgreSQL its README names; the
mirror's Dependabot proposes each new release with no cooldown. The object store is the Versity S3
gateway, which keeps S3 object lock in compliance mode over a POSIX
directory, for the published-head sink's suite.

No image the testkit, CI or the quickstart pulls comes from Docker Hub,
whose rate limit fails CI runs on shared runners. Each Docker Hub image is
pulled from the family mirror, FerroHEALTH/mirror, which publishes it as
`ghcr.io/ferrohealth/mirror/<Docker Hub path>` with its tag and the digest
of its image index unchanged, so a row below is the upstream image's own pin
on GHCR. `scripts/checks/image-registry.sh` refuses a testkit, workflow or
compose image on Docker Hub, and a mirror reference not pinned by both tag
and digest.

To refresh a mirrored image, bump its source in FerroHEALTH/mirror first:
its Dependabot proposes each new tag and digest (PostgreSQL majors are a
deliberate change), and the merge copies the image to GHCR. Then move the
testkit constant or the workflow reference and its row below to the new tag
and digest in one pull request here. A new image is added to the mirror the
same way before a reference here names it.

| Item | Pin | Repeated in |
|---|---|---|
| PostgreSQL test image | `ghcr.io/ferrohealth/mirror/postgres:19.0@sha256:4ea94de574c17f0372722806c949757050fbb1cd7648410fe45d6bba275cc00e` | `tools/ferrotask-testkit/src/containers/mod.rs` |
| PostgreSQL 18 test image | `ghcr.io/ferrohealth/mirror/postgres:18.7@sha256:64c8b0d31e4ab6ea665e8426ea406a94bf52de3c05b3a4a8bf713704eefa9328` | `tools/ferrotask-testkit/src/containers/mod.rs` |
| Reference CDR image | `ghcr.io/ferrohealth/ferroehr:6.0.0-rc10@sha256:a9b64f698b9673c88971cf860e0acf88ff131ae9369d87f365f0bc875cc01cbc` | `tools/ferrotask-testkit/src/containers/mod.rs`, `compose.yaml` |
| Reference CDR database image | `ghcr.io/ferrohealth/ferroehr-postgres:6.0.0-rc10@sha256:54700b0803219d3ede01899f30d7dab0e9801bfbe0443d211fdb5f1fde1b84e0` | `tools/ferrotask-testkit/src/containers/mod.rs`, `compose.yaml` |
| EHRbase image | `ghcr.io/ferrohealth/mirror/ehrbase/ehrbase:2.40.0@sha256:d2c1452b3456a3f3c8bb99db5b6b2c203388246a9b6667376033b9ed365ca732` | `tools/ferrotask-testkit/src/containers/mod.rs` |
| EHRbase database image | `ghcr.io/ferrohealth/mirror/ehrbase/ehrbase-v2-postgres:16.2@sha256:abe14e8f9ba33cabc9946c6c17c5aa95b64b35387f266cd20a894149203196d7` | `tools/ferrotask-testkit/src/containers/mod.rs` |
| Object store test image | `ghcr.io/ferrohealth/mirror/versity/versitygw:v1.12.0@sha256:6c597c8e9f7aa4ea25ebc1c414349949d1b385a08eac84705e1ec2a876bb8158` | `tools/ferrotask-testkit/src/containers/mod.rs` |
| BuildKit image | `ghcr.io/ferrohealth/mirror/moby/buildkit:v0.35.2@sha256:806a47f64ca083ba5729962932a9a5221cce2caf09948e20e671161835091f0c`, the GHCR mirror of `moby/buildkit:v0.35.2` | `.github/workflows/release-dry-run.yml`, `.github/workflows/release-image.yml`, `.github/workflows/scan-and-tag.yml` |

## Specification corpora

Each tree under `docs/specs/` is fetched by its `scripts/vendor/<corpus>.sh`
from the commit its row pins, verbatim, with a `PROVENANCE.md` that records
the source, the pin, the licence and status statements and the sha256 of
every file (`.claude/rules/vendored-inputs.md`, `docs/architecture.md`
section 14). The Tree sha256 is the digest of `scripts/lib/tree-digest.sh`:
the sha256 over the sorted per-file `sha256  ./path` listing, with the
tree's `PROVENANCE.md` and `patches/` left out. A vendor script refuses to
write a tree whose digest differs, and `scripts/checks/versions.sh`
recomputes it on every run, so an edited vendored file fails CI. A
correction is a patch under `docs/specs/<corpus>/patches/`, never an edit
(`docs/architecture.md` section 14.1).

| Item | Pin | Tree sha256 | Provenance |
|---|---|---|---|
| openEHR LANG (EL) | `openEHR/specifications-LANG` at `46406fe57c606aba7c0c7a9fd60a31bc7749c175`; EL DEVELOPMENT | `d401a988d5d61c08983d3e4e3126b6832ddfd62110a803156adf9fe546a26057` | `docs/specs/lang/PROVENANCE.md` |
| openEHR ITS-REST | `openEHR/specifications-ITS-REST` tag `Release-1.1.0` at `24058992d5fa96e8dfbd855d9c133f328387fc09`; EHR, Query, Definition, System STABLE | `47c0ec92d9a6537876bd999f42448336e86b8b5e2f3e1d63a01f2016a1563a69` | `docs/specs/its-rest/PROVENANCE.md` |
| HL7 CDS Hooks | `HL7/cds-hooks` tag `v2.0.1` at `9eb3da2ae1c06d96f67e4c290d98a3514cfb7d93`; `2.0.1`, STU 2 Release 2, Technical Correction 1 (`hl7.fhir.uv.cds-hooks`) | `3057b60a2dc5614a46a6e6f06c0ed98e76d2b1647d6ace506ea9142f5bdc6f8a` | `docs/specs/cds-hooks/PROVENANCE.md` |
| openEHR BASE (BMM) | `openEHR/specifications-BASE` at `8c3b8514af0718c6e64360321cea2f4e95121443`; the schema `openehr_base_1.3.0`, development | `14c6ed5ce640eba84d7dc8cad76cd657a3d1d33ad05ad58f48e7092075819c57` | `docs/specs/base/PROVENANCE.md` |
| openEHR RM (BMM) | `openEHR/specifications-RM` at `86bdc8c0bdf80e840a8a8e67a93c1c2b63680bb3`; the schema `openehr_rm_1.2.0`, development | `086c7b926f74c84655402a24f6eaafa524420bba2f2b6daf0ebf9092f4b91fa4` | `docs/specs/rm/PROVENANCE.md` |

## Specifications without a vendored tree

The pins of `docs/architecture.md` section 3 that FerroTASK reads through a
published crate, a published page or a family product, with no tree of its
own under `docs/specs/`. `scripts/checks/versions.sh` holds every backticked
value of a Pin cell against each file the row's "Repeated in" cell names.

| Item | Pin | Ground | Repeated in |
|---|---|---|---|
| EL grammar | `openEHR/openEHR-antlr4` `reader_common/src/main/antlr/{ElParser,ElLexer}.g4` at `767ce2137eef5fbf4e74251280244a831c2c874c`, the commit `openehr-lang` `0.19.0` parses | the grammar EL Appendix A includes; `openehr-lang` vendors and parses it, and FerroTASK keeps no second copy (`scripts/checks/versions.sh` refuses any tracked `*.g4`) | `docs/architecture.md` |
| openEHR BASE | `Release-1.2.0`, `openEHR/specifications-BASE` at `fba868df1fad9fe15ae0483f3e3ac1c3fa94d735`; STABLE | the foundation types the engine uses, read through `openehr-base` | `docs/architecture.md` |
| openEHR RM | `1.1.0`, the `v1_1` module of `openehr-rm` | the RM the engine's values and bindings name | `docs/architecture.md` |
| openEHR AQL | `Release-1.1.0`, `openEHR/specifications-QUERY` at `b03c48000d17eeae1e4f8868bfba3dfb59df8b3f`; STABLE | the query language of input bindings and stored queries, read through `openehr-query` | `docs/architecture.md` |
| HL7 FHIR terminology | `R4`, the terminology module | the version every terminology query of section 5.4 speaks, through `ferrobridge-term` | `docs/architecture.md` |
| SMART App Launch | `2.2.0` (STU 2.2), <https://hl7.org/fhir/smart-app-launch/STU2.2/>, through `ferrohealth-smart` | the family's resource-server crate, which FerroSMART builds to that release | `docs/architecture.md` |
| PostgreSQL | `18` and `19` | the family's database lines: 19 the default, 18 the oldest the store runs on | `docs/architecture.md` |

## Family crates

The published crates of `docs/architecture.md` section 24. A crate is pinned
here before the issue that adds it as a dependency, and that issue moves the
row to the newest release of its day. `scripts/checks/versions.sh` fails a
dependency line that names a crate of this table with another version. `ferrohealth-ui` and `ferrohealth-openpgp-pq` are pinned exactly, and `pgp` (rPGP), whose types the public API of `ferrohealth-openpgp-pq` names, is pinned exactly at `=0.22.1` beside it.

| Crate | Pin | Home |
|---|---|---|
| `openehr-base` | `0.19.0` | FerroEHR |
| `openehr-rm` | `0.19.0` | FerroEHR |
| `openehr-its` | `0.19.0` | FerroEHR |
| `openehr-query` | `0.19.0` | FerroEHR |
| `openehr-sdt` | `0.19.0` | FerroEHR |
| `openehr-adl` | `0.19.0` | FerroEHR |
| `openehr-am` | `0.19.0` | FerroEHR |
| `openehr-term` | `0.19.0` | FerroEHR |
| `openehr-lang` | `0.19.0` | FerroEHR |
| `openehr-proc` | `0.19.0` | FerroEHR |
| `openehr-cds` | `0.19.0` | FerroEHR |
| `ferrohealth-config` | `0.5.3` | FerroSYS |
| `ferrohealth-secret` | `0.2.3` | FerroSYS |
| `ferrohealth-telemetry` | `0.6.5` | FerroSYS |
| `ferrohealth-health` | `0.1.1` | FerroSYS |
| `ferrohealth-server` | `0.17.0` | FerroSYS |
| `ferrohealth-usage-report` | `0.10.0` | FerroSYS |
| `ferrohealth-perf` | `0.33.2` | FerroSYS |
| `ferrohealth-openpgp-pq` | `=0.2.0` | FerroSYS |
| `ferrohealth-smart` | `0.45.0` | FerroSMART |
| `ferrohealth-session` | `0.43.0` | FerroSMART |
| `ferrohealth-ui` | `=0.6.14` | FerroUI |
| `ehds-logging` | `0.50.0` | FerroAUDIT |
| `ihe-atna` | `0.50.0` | FerroAUDIT |
| `fhir-types` | `0.10.0` | FerroBRIDGE |
| `ferrobridge-term` | `0.38.0` | FerroBRIDGE |
| `ferrobridge-fhirpath` | `0.13.0` | FerroBRIDGE |

## Contracts

The machine-readable contracts of family services FerroTASK reports to,
vendored for its tests by the script each row names. The pin is the
repository, the commit and the sha256 of the schema; the script refuses a
schema whose digest differs.

| Item | Pin | Fetched by |
|---|---|---|
| FerroPULSE report envelope v2 | `FerroHEALTH/FerroPULSE` at `798d724fb71b4fb874e39072f6d7b9432b3155ea`, schema sha256 `df975be68676ee6c4373bf21d2825207dafdcec59e2c41c280a7c6a504501446` | `scripts/vendor/ferropulse-schemas.sh` |

## Family scripts

Scripts another FerroHEALTH repository owns, vendored here verbatim
(FerroHEALTH/FerroSYS#584). A row pins a copy to its master: the repository
that holds the master at the same path, the master commit, and the sha256 of
the file there; a path ending in `/` pins every file of that directory
through one digest. CI runs `scripts/checks/family-scripts.sh --check`,
which fails when a copy's sha256 differs from its pin, and
`scripts/checks/pin-freshness.sh` reports a pin behind its master's newest
commit as stale. Never fix a copy in place: fix the master, then run
`scripts/checks/family-scripts.sh` to re-vendor every pinned copy and move
its pin.

| Script | Master | Pin |
|---|---|---|
| `scripts/checks/badge-logos/` | `FerroHEALTH/FerroSMART` | commit `0203d3fa8ac33fca5d1e3874550cfd2d22480ae1`, sha256 `2043758345e2057796c3b91ee351fa6aa57d6712fbe6b0c1927e0802a85cf919` |
| `scripts/checks/family-scripts.sh` | `FerroHEALTH/FerroSYS` | commit `99904d7ee58189b9ebe5125e692ceb75fc64eb26`, sha256 `8afedc093f3d50f1c1a63b3f9bf00d90b9da3d2b6034014ce39200ebc160cae2` |
