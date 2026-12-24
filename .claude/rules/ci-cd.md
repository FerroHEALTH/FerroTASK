---
paths:
  - ".github/**"
  - "scripts/**"
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# CI/CD and supply-chain discipline

No specification governs this: our own design, grounded in the OWASP GitHub
Actions Security Cheat Sheet, SLSA v1.0, OpenSSF Scorecard, and Sigstore.

## What runs

- `.github/workflows/ci.yml`: the gate on every pull request, merge-group run
  and push to `main`. Its workflow, shell and guard tier is the `lint` job
  (zizmor, actionlint from its pinned image, shellcheck at
  `--severity=style`), on pull requests the `changelog-guard` job, and the
  `guards` job, which installs Rust for the guards that run a Rust tool
  (`draft-bmm.sh`, `forwarders.sh` and `semver.sh`). The `guards` job runs
  the self-test of every helper and guard, then each guard under
  `scripts/checks/`:
  - the ratchets `file-length.sh`, `duplication.sh` and `forwarders.sh`;
  - `draft-bmm.sh` (the drafts' schemas), `comment-style.sh --all`,
    `versions.sh` (the pins and licence headers), `corpus-isolation.sh`,
    `errata.sh`, `usage-report-off.sh`, `image-registry.sh`,
    `bash-compat.sh` and `todo-issues.sh` (the `TODO(#N)` guard);
  - the changelog guards `changelog-released.sh`, `changelog-structure.sh`,
    `scripts/release/changelog.sh --check` and `--check-preview`,
    `release-window.sh` and, on a release cut, `scripts/release/plan.sh
    fragments`;
  - `writing-style.sh`, `readme-badges.sh`, `conformance.sh --check`,
    `conflict-markers.sh`, `test-timing.sh`, `test-files.sh`,
    `generated-files.sh`, `one-form.sh`, `renaming-import.sh`,
    `design-record.sh`, `doc-length.sh` and `ci-gates.sh`;
  - `family-scripts.sh --check` over the "Family scripts" table of
    `docs/VERSIONS.md`;
  - on a pull request and in the merge queue, `crate-version-guard.sh` with
    `semver.sh` over the published crates
    (`.claude/rules/crates-publishing.md`).

  Each linter and guard is a step under `!cancelled()`, so one run reports
  every finding. The `conclusion` job needs every other job and is the
  single required status check on `main`.
- `.github/workflows/pr-guards.yml`: on a label event of a pull request and
  on the completion of its CI run, re-runs the changelog guard when the
  `no-changelog` label changed after it ran and the label now moves its
  verdict, so `conclusion` reports again in that run. It never waits for CI
  and decides nothing a merge depends on by itself.
- `.github/workflows/ci.yml`, the Rust tier: the `detect` job reads the
  packages a change reaches (`scripts/checks/affected.sh`; a path no rule
  names reaches everything), and `rustfmt` (`cargo fmt --all --check`),
  `clippy` (`--workspace --all-targets --locked -- -D warnings`, with and
  without `--all-features`), `nextest` (`cargo nextest run --workspace
  --locked`, with and without `--all-features`, and `cargo test --doc`),
  `rustdoc` (`RUSTDOCFLAGS=-D warnings`) and `cargo-deny` run when it
  reaches one, all needed by `conclusion`. `e2e` runs the container suites
  of the testkit, the store and the server with `FERROTASK_E2E=1` against
  the images `docs/VERSIONS.md` pins by digest, when the change reaches one
  of those packages (`affected.sh`'s `e2e_packages`). A push to `main` and a
  dispatch run every lane over every package. The cargo tools are pinned in
  `docs/VERSIONS.md`.
  `console` runs the console's Node lane (Vite Plus lint and format, the
  type check, the unit tests, the build and npm audit) and its Playwright
  screens, light and dark, desktop and phone, held to WCAG 2.2 AA by axe,
  and uploads them as `console-screens`, when the change reaches
  `ferrotask-console`; a merge group skips it.
- **A merge-group run is light** (owner 2026-11-25, clippy again 2026-12-09,
  `.claude/memory/merge-queue-light.md`): `lint`, `guards`, `rustfmt`,
  `clippy` with and without every feature, `cargo-deny`, `vex`, and in
  `nextest` a smoke set that compiles every test target with every feature
  and runs only the unit tests (`--lib --bins`). The full nextest runs, the
  doctests, the per-member build, `rustdoc`, `e2e` and the release rehearsal
  skip the queue, which the pull request already proved. `conclusion` reads
  a skipped lane as a pass. `scripts/checks/ci-gates.sh` refuses a
  job-level merge-group skip of a functional job, so the queue always
  lints, builds and unit-tests the merged tree.
- `.github/workflows/e2e-ehrbase.yml`: the server's and the testkit's
  container suites once more with `FERROTASK_E2E_CDR=ehrbase`, against
  EHRbase at its newest release (#649), on a pull request that changes a
  Rust input, daily and on dispatch. Informational: it is outside `ci.yml`
  and `conclusion`, and gates no merge. A case that meets an EHRbase
  deviation filed as an upstream report carries an expected-failure marker
  naming the report, and fails as "now passes, remove the marker" once
  EHRbase fixes it.
- `.github/workflows/fuzz.yml`: the three fuzz targets of `fuzz/` (the PROC 2.0.0
  definition reader, the CDS 3.0.0 module reader and the EL check), weekly
  and on dispatch, each for a bounded time over the drafts' examples. It is
  the one job on a nightly toolchain, which cargo-fuzz needs, saves no
  cache, gates no merge, and uploads the input that reproduces a crash.
- `.github/workflows/codeql.yml`: CodeQL over the `actions` and `rust`
  languages, on a push to `main`, weekly, and on a pull request that
  changes a workflow, an action or a Rust input; never on a merge group.
  Advisory.
- `.github/workflows/sonar.yml`: SonarQube Cloud, on a push to `main` and
  weekly, with the lcov report of an instrumented nextest run; scope in
  `sonar-project.properties`. Advisory, gating no merge. It skips with a
  notice while `SONAR_TOKEN` is not provisioned, and CI-based analysis
  needs Automatic Analysis turned off.
- `.github/workflows/docs.yml`: the site, <https://ferrotask.eu/>. It puts
  `website/site/` together with `@ferrohealth/site`
  (`scripts/site/assemble.sh`) on a pull request that changes the site or a
  badge it shows, and publishes it to GitHub Pages from `main` alone, on such
  a push and four times a day, since no push announces a release. The figures
  are the badges of `conformance/badges/`, never typed; every address of
  `website/site/addresses.txt` has to answer. It is outside `conclusion`.
- `.github/workflows/scorecard.yml`: OpenSSF Scorecard, published to the
  OpenSSF API and to code scanning.
- `.github/dependabot.yml`: the `github-actions` ecosystem, weekly, with a
  seven-day cooldown.

- The release lane (`docs/release.md`): `release.yml`, dormant until a `v*`
  tag, with the reusable `release-build.yml` and `release-image.yml`, which
  keep the signing identity out of reach of the build steps (SLSA Build
  Level 3), `scan-and-tag.yml`, and the weekly `image-scan.yml`.
  `release-dry-run.yml` is its rehearsal: `ci.yml` calls it when the
  `detect` job's `release` output is true, and `conclusion` needs it, so a
  red rehearsal blocks the merge and a skipped one passes.

- `.github/workflows/bench-history.yml`: the execution history benchmark,
  weekly and on dispatch, with synthetic data only (#430). It runs
  `ferrotask-bench history`, fails when append p99 at 100,000 records
  exceeds append p99 at 1 record by more than 10 percent, and uploads the
  results a maintainer commits as `conformance/bench/history.json`.

- `.github/workflows/ratchet-tighten.yml`: the daily and dispatched lane
  that runs the ratchet guards' `--update` on `main` and pushes one branch,
  `chore/ratchet-tighten`, holding only the lowered baselines, from which a
  maintainer opens the pull request (Actions may open none here). Each push
  to `main` moves an open tightening pull request or the hand-off branch to
  the counts measured there, and closes it or deletes the branch when
  nothing falls there or a guard fails (#818). The guards themselves run in
  the `guards` job of `ci.yml`: `file-length.sh`, `duplication.sh` (jscpd,
  pinned in `docs/VERSIONS.md`) and `forwarders.sh` (`tools/forwarders`).

- `.github/workflows/pin-freshness.yml`: weekly, on dispatch and on a pull
  request that changes it, `scripts/checks/pin-freshness.sh` (adapted from
  FerroSYS's) reads every tool `taiki-e/install-action` installs against
  the newest version the pinned action's manifest lists, and every family
  script against its master's newest commit. Each pin behind gets one
  issue, filed through `scripts/gh/fields.sh new` and rewritten while the
  pin stays behind; a pull request runs the filing as a dry run. It fails
  only when a manifest or a release could not be read.

## Workflow security (every workflow, no exceptions)

- **Every `uses:` is pinned to a full commit SHA** with a trailing `# vX.Y.Z`
  comment; Dependabot (`github-actions`) bumps them.
- **`permissions: {}` at workflow level**, with the minimum granted per job.
- **`persist-credentials: false`** on every `actions/checkout`.
- **No `${{ }}` context interpolation inside `run:`:** pass context through
  `env:`.
- **A publishing lane restores no build cache.**

Run `zizmor --min-severity=low .github/`, `actionlint` and `shellcheck
--severity=style` by hand before pushing a workflow or script change. A
finding is fixed, or carries a `# zizmor: ignore[audit]` or `# shellcheck
disable=SCnnnn` with its reason on the line it names; no `.shellcheckrc`
exists.

## Supply chain

- **A release is assembled as a draft and published last.** The fix for a bad
  cut is a new patch version, never a retag: immutable releases freeze a
  published release, and the `release-tags` ruleset stops a tag being moved
  or deleted.
- **Every tag is signed**, on the merge commit on `main`.
- **Always `--locked`**, and `Cargo.lock` is committed, once the workspace
  exists.
- **The crates publish through Trusted Publishing** (OIDC, no long-lived
  token), with a dry run on every pull request, once a crate is published.

## Never

- Never unpin a `uses:`, widen a job's permissions without cause, interpolate
  context into `run:`, or restore a cache in a publishing lane.
- Never weaken a gate to go green (`testing.md`); fix the cause.
- **Never add AI or Claude attribution** to any commit, PR, or release text.

## Official documentation (durable citations)

- OWASP GitHub Actions Security Cheat Sheet:
  <https://cheatsheetseries.owasp.org/cheatsheets/GitHub_Actions_Security_Cheat_Sheet.html>
- SLSA v1.0: <https://slsa.dev/spec/v1.0/>
- OpenSSF Scorecard: <https://github.com/ossf/scorecard-action>
- Trusted Publishing on crates.io: <https://crates.io/docs/trusted-publishing>
