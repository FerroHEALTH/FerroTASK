---
paths: ["crates/**", "Cargo.toml", "Cargo.lock", "scripts/checks/crate-version-guard.sh", "scripts/checks/semver.sh", "scripts/lib/public-deps.sh", ".github/workflows/release.yml"]
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Published crates discipline (crates.io)

The `crates/*` members whose manifests do not say `publish = false` are the
crates FerroTASK publishes on crates.io under their plain names, so other
projects can depend on them: `ferrotask-tp`, `ferrotask-cds-hooks`,
`ferrotask-engine` and `ferrotask-operator-api`. `ferrotask-cdr`,
`ferrotask-cds` and `ferrotask-store` say `publish = false`, and the server
and console (`app/*`) and the tools (`tools/*`) are never published. Every
member is BUSL-1.1, the workspace licence. Published versions are immutable,
so version hygiene is a hard rule, held by `scripts/checks/crate-version-guard.sh`
and `scripts/checks/semver.sh` in the `guards` job of `ci.yml`. No
specification governs this: our own design, FerroBRIDGE's rule of the same
name in FerroTASK's terms.

None of the four is on crates.io yet. Each holds `0.0.0` in its manifest
until its first publish, and a member at 0.0.0 is outside the crate line:
its content changes freely and the guards leave it out.

## Two version lines

- **The product version** is the workspace `version` in the root
  `Cargo.toml` (the server, the console, the release tag `vX.Y.Z`,
  `docs/VERSIONS.md`).
- **The crate line** is the `version` in each publishable
  `crates/*/Cargo.toml`. It never adopts the product version or a
  specification version; it is the crates' own SemVer line, which a member
  joins at its first publish.

## The bump rule

- **A member's version steps once per publish, not once per merge.** A pull
  request that changes any packaged content of a published member leaves
  that member at a version above its newest release on crates.io and not
  below the target branch's. When the target branch already holds an
  unpublished version, the pull request keeps it; when the branch is at the
  published version, the pull request takes the step. A version names what
  one publish uploads, and crates.io refuses a second upload under it, so two
  pull requests that change one crate between publishes share its next
  version and never race in the merge queue. Packaged content is `src/**`,
  `README.md`, `LICENSE` and `Cargo.toml`; tests and benches are not
  packaged and need no bump. A root `[workspace.dependencies]` entry a
  member consumes is packaged content too, because `cargo package` renders
  the concrete requirement.
- The member's own `Cargo.toml`, any internal requirement in the root
  `[workspace.dependencies]` table, and `Cargo.lock` move together
  (`cargo update -w` in the same pull request). The guard fails a half-done
  bump and a stale lock.
- Escape: the `no-crate-bump` pull-request label, only when the diff
  provably alters no packaged bytes. The label joins with the first
  published crate; the `guards` job reads it when it exists.
- Not every bumped version is published; gaps in the published sequence
  are normal. Publishing different content under an existing version is
  what is forbidden, and crates.io refuses it.
- **A published crate follows the Cargo SemVer rules and no rule of its
  own.** The Cargo Book, "SemVer Compatibility"
  (<https://doc.rust-lang.org/cargo/reference/semver.html>), is the one
  authority. A 0.y.z release "can treat changes in "y" as a major release,
  and "z" as a minor release", so a breaking change bumps the minor while
  the crate is 0.x (0.1.240 to 0.2.0) and a compatible change may bump
  either. That is the rule Cargo reads a caret requirement by
  (<https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#caret-requirements>).
  `cargo-semver-checks` is the judge (`scripts/checks/semver.sh`, pinned in
  `docs/VERSIONS.md`). It runs every lint (`--release-type patch`) and
  names the level the change needs, and the step from the baseline must
  reach that level. CI judges every changed published crate against the
  target branch, or against its newest release on crates.io while the
  branch holds an unpublished version. Each crate is judged on the judge's
  default feature set and, when it has features, on
  `--only-explicit-features`: the `cargo-semver-checks` README says the
  judge does not catch "breaking changes that exist when only a subset of
  all crate features are activated". `crate-version-guard.sh` refuses two
  steps only: a minor step whose patch is not 0, which SemVer 2.0.0 §7
  forbids (<https://semver.org/#spec-item-7>), and a step out of 0.x, which
  is an owner decision. It measures the step from the newest release, read
  from the crates.io sparse index
  (<https://doc.rust-lang.org/cargo/reference/registry-index.html>), and
  fails when the index cannot be read. A new variant goes at the end of an
  enum, since the judge counts a moved discriminant as a break.
- **A public dependency moved to an incompatible version is a breaking
  change.** The Cargo Book chapter's introduction counts as breaking the
  "changes that will cause cargo and rustc to fail to build something that
  previously worked", and a type of the dependency in the crate's API
  becomes another type on the new line; the `cargo-semver-checks` README
  lists "breaking type changes" among what the judge does not catch. For a
  0.x dependency the incompatible step is the left-most non-zero component
  (`openehr-proc` 0.19 to 0.20). The crate bumps its minor, measured from
  its newest release. A public dependency is a family crate (`openehr-*`,
  `ferrohealth-*`, `ferrobridge-*`, `fhir-types`, `ihe-*`, `ehds-logging`),
  a sibling of this workspace, or a third-party crate the member declares in
  the `public-dependencies` array of its `[package.metadata.ferrohealth]`
  table (`scripts/lib/public-deps.sh`). Both guards refuse a patch step for
  a member whose public dependency moved line.
- **A consumer outside this workspace requires a crate of the line by a
  caret range** (`ferrotask-tp = "0.1"`), so one compatible release serves
  every crate in its build. Each published crate's README states that
  range, and `crate-version-guard.sh` checks it names the line the manifest
  is on. A pull request that breaks a public API says so in its body and
  its changelog fragment, naming what a consumer changes.
- **A crate of this line requires a sibling of this workspace exactly**
  (`version = "=X.Y.Z"`): the siblings are built, tested and released
  together from one commit, so a published crate names the one sibling
  release it was verified with. `crate-version-guard.sh` fails a range
  between workspace crates on every run.
- **A crate of this line takes a caret requirement on another family shared
  crate** (owner decision 2026-10-26), because those lines never break on a
  patch. The products pin every shared crate as `docs/VERSIONS.md` says.

## The publish lane

The release lane's crates.io leg joins with the first published crate
(`release.yml`, `docs/release.md`). It publishes the members one at a time
in dependency order through crates.io Trusted Publishing (OIDC through
`rust-lang/crates-io-auth-action`), with no long-lived token in the
repository and no restored build cache (`ci-cd.md`), and reads the registry
back before it reports success. `cargo publish --workspace --dry-run
--locked` then runs on every pull request, so a packaging failure is found
before a release reaches the registry.

## Owner steps (once per crate, and once for the environment)

1. The first version of a crate cannot use Trusted Publishing: the owner
   publishes it locally from the merged `main` after `cargo login`.
2. On crates.io, each crate's Settings, Trusted Publishing: a GitHub entry
   for repository owner `FerroHEALTH`, repository `FerroTASK`, workflow
   `release.yml`, environment `crates-io`.
3. The `crates-io` GitHub environment carries the owner as required
   reviewer.

## Before publishing: the C-STABLE adjudication

`reliability.md` deviates from C-STABLE while the crates are unpublished.
Every pre-1.0 dependency that appears in a published crate's public API is
adjudicated before the first publish, and again whenever the line
graduates past 0.x.

## Official documentation (durable citations)

- The Cargo Book, SemVer Compatibility: <https://doc.rust-lang.org/cargo/reference/semver.html>
- `cargo-semver-checks` README, v0.52.0: <https://github.com/obi1kenobi/cargo-semver-checks/blob/v0.52.0/README.md>
- Trusted Publishing on crates.io: <https://crates.io/docs/trusted-publishing>
- `cargo publish`: <https://doc.rust-lang.org/cargo/commands/cargo-publish.html>
