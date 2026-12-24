<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Cutting a release

No specification governs the release procedure: our own design, the
FerroHEALTH family's, adopted from FerroBRIDGE unchanged
(`docs/architecture.md` section 17). A release is the signed tag `vX.Y.Z` on
the merge commit of the release pull request on `main`;
`.github/workflows/release.yml` does the rest (`.claude/rules/ci-cd.md`). The
workflow is dormant until a `v*` tag is pushed. The product version is the
`[workspace.package]` version of the root `Cargo.toml`, which the server
crate inherits, and the tag.

## The release pull request

On the branch `release/vX.Y.Z`:

1. **The milestone is empty.** Every issue and pull request of the milestone
   titled `vX.Y.Z` is closed or moved; the release refuses the tag otherwise
   (`scripts/release/milestone.sh check vX.Y.Z`).
2. **Bump the product version.** Set the `[workspace.package]` version in
   `Cargo.toml`, run `cargo update -w`, set the `Product version` row of
   `docs/VERSIONS.md`, and set the image tag `compose.yaml` defaults to for
   the server and the console (`${FERROTASK_VERSION:-X.Y.Z}`), the file each release attaches as the
   quickstart. The release plan refuses them apart.
3. **Cut the changelog.** Run `scripts/release/changelog.sh --assemble X.Y.Z
   YYYY-MM-DD`: it writes `## [X.Y.Z] - YYYY-MM-DD` under a fresh, empty
   `## [Unreleased]` from the fragments under `changelog.d/` and `git rm`s
   the fragments (`changelog.d/README.md`). The date is the day of the cut:
   the release notes count the support period from it. Read the section as
   the release notes, and reread the reason of a Security section
   (§ Security entries).
4. **The preflight passes** (§ Preflight).

## The release window

The release window opens when the release pull request assembles the
fragments into `## [X.Y.Z]` and closes when `vX.Y.Z` is pushed. Inside it
`changelog.d/` holds no fragment, so the commit you tag has none left
unassembled, which the preflight refuses. `scripts/checks/release-window.sh`
enforces this in CI's `guards` job, on every pull request, merge-group run
and push to `main`. The guard fails when the newest version section of
`CHANGELOG.md` has no pushed tag and `changelog.d/` holds any fragment:

- **A fragment-bearing pull request waits for the tag.** While the cut is on
  `main` and untagged, its merge group fails the guard. Re-run it after the
  tag is pushed. A pull request without a fragment merges as usual.
- **The release pull request assembles last.** When a fragment lands on
  `main` after the release branch assembled, the release pull request's
  merge group fails the guard. Merge `main` into the release branch, restore
  main's changelog with `git restore --source=origin/main --staged --worktree
  -- CHANGELOG.md changelog.d` and commit it, run
  `scripts/release/changelog.sh --assemble X.Y.Z YYYY-MM-DD` again, and queue
  it again. The assembler removes each fragment with `git rm`, which refuses a
  fragment staged and not committed.
- **The release commit merges through the queue, never past it.** A
  release change that moves the workspace version also runs
  `scripts/release/plan.sh fragments vX.Y.Z` in the `guards` job, so a cut
  whose merge-group tree holds a fragment it did not assemble fails there,
  and on the push to `main` when it was merged past the queue. At v0.0.2 the
  queue refused the release pull request on this window and it was then
  merged past the queue, leaving two fragments at the commit to be tagged.
- **Tag right after the release commit merges** (§ The tag), so the window
  stays short.

`bash scripts/checks/release-window.sh --self-test` covers a fragment landing
between the cut and the tag, a tag that exists only on origin, and an origin
that cannot be asked. No specification governs the window: our own design.

## Security entries

Two rules of Regulation (EU) 2024/2847 hold every Security section, and
`scripts/checks/changelog-security.sh` checks both: CI runs it on every pull
request over `[Unreleased]` with every fragment folded in
(`scripts/release/changelog.sh --check-preview`), and the release `plan` job
over the section it cuts.

- **Every entry names its advisory** (Annex I Part II(4), (8)). A Security
  entry carries the `GHSA-` id of the FerroTASK security advisory drafted for
  the fix and published with the release (`SECURITY.md`), or, for a
  dependency finding an OpenVEX statement shows does not affect FerroTASK,
  the path of that statement under `security/vex/`, which must exist.
- **A security fix ships alone, or says why not** (Annex I Part II(2)). A
  release whose Security section sits beside any other section opens that
  section with one paragraph, `Shipped with functional changes because:`
  and the reason on the same line.

## Preflight

The `plan` job verifies every release fact at the tagged commit before
anything is built or published. Its checks are one list,
`scripts/release/plan.sh`, and `scripts/release/preflight.sh` runs the same
list on your machine:

```sh
scripts/release/preflight.sh vX.Y.Z
scripts/release/preflight.sh vX.Y.Z --notes /tmp/notes.md   # keep the notes
```

Run it on `release/vX.Y.Z` once the cut is committed, and again on `main`
after the merge, at the commit you are about to tag. It exits 0 when the
`plan` job would pass, names every check that refuses, and prints the path
of the release notes it composed. You need `gh` logged in, because the
milestone check reads the tracker.

| Check | Script |
|---|---|
| The milestone titled as the tag holds no open item | `scripts/release/milestone.sh check` |
| The root `Cargo.toml`, the `Product version` row and the `compose.yaml` image tag name the tag's version, and the server crate inherits it | `plan.sh` |
| Every section of the changelog holds Keep a Changelog types, each once | `scripts/checks/changelog-structure.sh` |
| The section being cut opens its `### Security` with the reason when it sits beside other changes, and every Security entry names a GHSA id or an existing `security/vex/` path | `scripts/checks/changelog-security.sh --section X.Y.Z` |
| No fragment is left under `changelog.d/` | `plan.sh` (`scripts/release/changelog.sh --check`) |
| The previous release resolves from the pushed tags (none for the first) | `plan.sh prev-tag` |
| A stable release holds every benchmark measure of its previous release: each row of `conformance/bench/measures.tsv` read from the committed results at both tags, every worsening refused unless `conformance/bench/accepted.tsv` accepts it for this tag with a reason; a release candidate and the first release are not compared | `scripts/release/bench-compare.sh` |
| The changelog section becomes the notes, with the support period appended: the month five years after the heading's date (Art 13(19)) | `plan.sh notes` |

To add a release fact, add a function and a line to `list()` in
`scripts/release/plan.sh`; the `plan` job and the preflight both pick it up.

## The tag

After the release pull request merges and the preflight passes on `main`,
tag its merge commit signed and push the tag:

```sh
git tag -s vX.Y.Z -m vX.Y.Z <merge-commit>
git push origin vX.Y.Z
```

A tag with a suffix (`vX.Y.Z-rc.1`) publishes a pre-release, which closes no
milestone and has no support period. A pushed tag is never moved or deleted;
a bad cut ships forward as a new patch version.

## The legs

Every artefact is built in a reusable workflow, which runs on a VM its caller
cannot add steps to, so the signing identity is out of reach of the build
steps: SLSA v1.2 Build Level 3 (SLSA, Build requirements; GitHub, "Using
artifact attestations and reusable workflows to achieve SLSA v1 Build Level
3").

| Leg | Workflow | What it produces |
|---|---|---|
| `plan` | in `release.yml` | the checks of § Preflight and the release notes |
| `github-release` | in `release.yml` | the draft, and the quickstart `compose.yaml` with `secrets.sh`, which makes its secrets, and its HTTPS overlay, `compose.caddy.yaml` and `Caddyfile`, each with its `.sha256sum` |
| `build-binaries` | `release-build.yml`, once per binary (`ferrotask`, the server, and `ferrotask-console`) and target (`x86_64` and `aarch64`, `gnu` and `musl`), each on a runner of its own architecture | `<binary>-vX.Y.Z-<target>.tar.gz` built with `cargo auditable` and no cache, its `.sha256sum`, a CycloneDX source SBOM (`.cdx.json`) and an SPDX build SBOM (`.spdx.json`), the provenance and both SBOMs attested, attached as `.sigstore.json` bundles and an `.intoto.jsonl`; the musl binaries are statically linked |
| `build-image` | `release-image.yml` | verifies both musl tarballs against `release-build.yml` before it unpacks them, builds `docker/Dockerfile` (distroless static, pinned by digest) for `linux/amd64` and `linux/arm64` with no cache, pushes `ghcr.io/ferrohealth/ferrotask` by digest with no tag, attests the index and both manifests (SLSA provenance, an SPDX SBOM per manifest) as OCI referrers, and verifies its own output as a consumer would |
| `build-console-image` | `release-image.yml` | the same for the console: `docker/console/Dockerfile` on the same base, pushed as `ghcr.io/ferrohealth/ferrotask-console` |
| `vulnerability-record` | in `release.yml` | Trivy over both pushed images (both platforms) and the tarballs of both binaries at every severity, fixed or not, with the database `scripts/release/trivy-db.sh` downloaded, which it refuses when it is over 24 hours old and whose date the record carries; `scripts/checks/vex-coverage.sh` refuses the release while a finding has no OpenVEX judgement under `security/vex/`, and the record and the raw reports are attached to the draft |
| `scan-and-tag` | `scan-and-tag.yml` | the gate of `trivy.yaml` (HIGH and CRITICAL with a fix) on the digest, then the tags `X.Y.Z` and, for a release that is not a pre-release, `X.Y` and `latest`, each verified after it is applied |
| `scan-and-tag-console` | `scan-and-tag.yml` | the same gate and tags for the console's digest |
| `finalize-release` | in `release.yml` | publishes the draft once every asset is attached |
| `milestone` | in `release.yml` | closes the milestone once every leg succeeded |

Both `scan-and-tag` legs and `finalize-release` run only after the
vulnerability record, so a refused release is neither published nor tagged.
A crates.io leg joins the lane with the first published crate.
Verify what a release published:

```sh
gh attestation verify ferrotask-vX.Y.Z-x86_64-unknown-linux-musl.tar.gz \
  --repo FerroHEALTH/FerroTASK \
  --signer-workflow FerroHEALTH/FerroTASK/.github/workflows/release-build.yml
gh attestation verify oci://ghcr.io/ferrohealth/ferrotask:X.Y.Z \
  --repo FerroHEALTH/FerroTASK \
  --signer-workflow FerroHEALTH/FerroTASK/.github/workflows/release-image.yml
gh attestation verify oci://ghcr.io/ferrohealth/ferrotask-console:X.Y.Z \
  --repo FerroHEALTH/FerroTASK \
  --signer-workflow FerroHEALTH/FerroTASK/.github/workflows/release-image.yml
```

After the first release that publishes an image, the owner sets its GHCR
package (`ghcr.io/ferrohealth/ferrotask`, `ghcr.io/ferrohealth/ferrotask-console`)
to public visibility and links it to this repository; a new package is
private by default.

## The rehearsal before every merge

`ci.yml` calls `release-dry-run.yml` when a change reaches the shipped
server or console or touches the lane, the image or the quickstart (the `release`
output of `scripts/checks/affected.sh`), and its `conclusion` job needs the
result, so a red rehearsal blocks the merge and a skipped one passes. It
runs on pull requests and in the merge queue, with the commands of the
build legs (`scripts/release/build.sh`): the commit being built named as
`FERROTASK_GIT_SHA`, so the server carries the revision its usage report
names, the console the one its `--version` reports, and the packaging
refuses a binary that does not, the four tarballs
of each binary with their checksums and both SBOMs, the two two-platform
images from the staged musl binaries, then the quickstart with its
`family` profile on the linux/amd64 images against PostgreSQL over
verified TLS, where the console's signed-in operator reads the server's
REST API, and the vulnerability record over the images and the musl
tarballs. It holds a read-only token and publishes nothing; the attestations
need the release's OIDC identity and are made only by the tag's run.

## The published image, every week

`image-scan.yml` scans the server and console images at `latest` each Monday with `trivy.yaml`
and every OpenVEX document under `security/vex/` applied, and files or
comments on one tracking issue when a finding remains. An image not
yet published is named and skipped. `scripts/security/scan-images.sh` runs the
same scan locally, and with `--candidate <ref>` over an image you built.

## A security fix

The steps are [`post-market.md`](post-market.md). An accepted advisory in
`deny.toml` needs its statement in `security/vex/rust-advisories.toml`, and
`scripts/security/vex-generate.sh` regenerates the published document
(`security/vex/README.md`). A finding in an image or a binary that does not
affect FerroTASK gets its statement in an OpenVEX document under
`security/vex/` with the product `pkg:oci/ferrotask` or
`pkg:cargo/ferrotask-server` for the server, `pkg:oci/ferrotask-console` or
`pkg:cargo/ferrotask-console` for the console, which the release's vulnerability record and
the weekly image scan both read.
