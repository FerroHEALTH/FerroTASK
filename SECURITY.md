<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Security Policy

FerroTASK is the FerroHEALTH family's task planning and decision support
server for openEHR. This document carries what is particular to
FerroTASK: the versions that receive security fixes, where to report, the
response times it commits to, its scope, and how a fixed vulnerability is
published.

The vulnerability-handling policy every FerroHEALTH product shares is on one
page of the family book, written by the manufacturer, Cadasto B.V.:
<https://ferrohealth.eu/docs/security.html>. It covers what happens after you
report, coordinated disclosure and credit, how a fix and its advisory reach
you, the support period, and what the manufacturer reports to the
authorities under the Cyber Resilience Act.

## Supported versions

FerroTASK is on its pre-1.0 line, and its newest release is v0.0.5
(2026-12-15). Only the newest release is supported, a pre-1.0 one included.
When a new release is published, every earlier release
stops receiving fixes: there are no maintenance branches, no long-term-support
line and no backports. If you are not on the newest release, upgrade;
upgrading is free. Under the Cyber Resilience Act, Cadasto B.V. commits to
keep publishing security fixes for at least five years after each release
(Regulation (EU) 2024/2847 Art 13(8)) and ships them only in the newest
release (Art 13(10)).

- **The end month:** the release notes of each release state the month and
  year its five years end (Art 13(19) and Annex II point 7), counted from the
  date of its changelog heading. It is the date until which Cadasto B.V.
  keeps shipping fixed releases; the release itself is supported only while
  it is the newest.
- **Where fixes ship:** a security fix ships in a new release. Where it is
  technically feasible, that release is a patch with the fix alone (Annex I
  Part II(2)); when a functional change has to ship with it, the release's
  `### Security` section opens with "Shipped with functional changes
  because:" and the reason, and the release notes carry it.
- **Updates stay available:** a published release, its tag and its assets
  are never deleted or modified, so each security update stays available for
  at least ten years or the rest of the support period, whichever is longer
  (Art 13(9)). The remedy for a defect is always a new version.

To hear of new releases and fixes, subscribe to the release feed,
`https://github.com/FerroHEALTH/FerroTASK/releases.atom`, and poll the
published advisories,
`GET https://api.github.com/repos/FerroHEALTH/FerroTASK/security-advisories`.

| Artifact | Supported version | Where fixes ship |
| --- | --- | --- |
| Every published FerroTASK artifact | the newest published release | the newest release |

A pre-release (a tag with a suffix, such as `v0.0.1-rc.1`) rehearses the
release lane and has no support period. `main` is unreleased and best effort.

## Reporting a vulnerability

**Do not open a public issue for a security vulnerability.** Report
privately, through either route:

- [GitHub private vulnerability reporting](https://github.com/FerroHEALTH/FerroTASK/security/advisories/new)
  ("Report a vulnerability" on the repository's **Security** tab), which
  needs a GitHub account and opens a private advisory visible only to you and
  the maintainer; or
- email to [security@cadasto.com](mailto:security@cadasto.com), the security
  address of Cadasto B.V., the manufacturer (CRA Art 13(17)), with
  "FerroTASK vulnerability" in the subject. No account is needed. The address
  has no published encryption key, so send the details you are comfortable
  sending by email and say that more is available; we will agree a channel
  for the rest.

Both routes reach the same people and the same procedure. Describe the issue,
the affected version or commit, and a reproduction if you have one. If you
have seen the vulnerability exploited, say so. The family policy lists what a
report should carry.

**Never include patient data in a report.** FerroTASK reads from and commits
to an openEHR CDR, so a reproduction is easy to build from real content by
accident. Redact it, or synthesize an equivalent case.

## Security advisories

Every report, from either route, gets a private draft GitHub security
advisory on this repository on receipt, and the draft is the record until the
fix ships. Fixed vulnerabilities in FerroTASK are published as those
advisories, with the fixing release and in the same hour as it. The
`### Security` entry for the fix in [`CHANGELOG.md`](CHANGELOG.md) carries the
advisory's `GHSA-` identifier, and the release notes repeat it. The steps this
repository follows are [`docs/post-market.md`](docs/post-market.md).

## Response times

FerroTASK is solo-maintained, so these are best effort rather than a
contractual service-level agreement. They are the times every product of the
Ferro family states: an acknowledgement within about 5 business days, and an
initial assessment (is it valid, how severe) within about 10 business days of
the report. A confirmed vulnerability is fixed in a new patch version,
published within the target for its severity, counted from the confirmed
assessment:

| Severity | Fixed release published within |
|---|---|
| Critical | 7 days |
| High | 30 days |
| Medium | 90 days |
| Low | the next release |

## Scope

In scope: the FerroTASK server, console and libraries in this repository, its
handling of work plans and decision modules, its build and release pipeline, and its
published artifacts.

Out of scope: a vulnerability in a third-party dependency with no
FerroTASK-specific impact (report those upstream), a vulnerability in the
openEHR CDR, the terminology server or another product a deployment points
FerroTASK at (report those to that project), and an issue that requires an
already-compromised host or a misconfiguration outside FerroTASK's control.

Each release carries a vulnerability record,
`ferrotask-vX.Y.Z-vulnerability-record.json`: every finding of a Trivy scan
of the image and the server tarballs, at every severity and fixed or not,
joined with the OpenVEX statement that judges it. The release is refused
while a finding has none. Findings that do not affect FerroTASK are argued as
OpenVEX documents under [`security/vex/`](security/vex/), with the
justification and an impact statement you can check; if you think one of
those arguments is wrong, that is a valid report. The published image is
scanned again every week with those documents applied.

## Verifying a release

Every binary and the image are built in an isolated reusable workflow, which
is what puts the signing identity out of reach of the build steps (SLSA v1.2
Build Level 3). The commands below check that, and they need
[GitHub CLI](https://cli.github.com/) 2.49 or later.

**The tarball came from this repository's release-build lane.**

```sh
gh attestation verify ferrotask-vX.Y.Z-<target>.tar.gz \
  --repo FerroHEALTH/FerroTASK \
  --signer-workflow FerroHEALTH/FerroTASK/.github/workflows/release-build.yml
```

`--signer-workflow` is the load-bearing half: without it, any workflow in the
repository would satisfy the check.

**The image came from this repository's release-image lane.**

```sh
gh attestation verify oci://ghcr.io/ferrohealth/ferrotask:X.Y.Z \
  --repo FerroHEALTH/FerroTASK \
  --signer-workflow FerroHEALTH/FerroTASK/.github/workflows/release-image.yml
```

Each platform manifest carries its own provenance and an SPDX SBOM: pass
`oci://ghcr.io/ferrohealth/ferrotask@sha256:<manifest digest>` in place of
the tag, and add `--predicate-type https://spdx.dev/Document/v2.3` to read the
SBOM attestation.

**The download is not corrupt.**

```sh
sha256sum -c ferrotask-vX.Y.Z-<target>.tar.gz.sha256sum
```

This proves only that the file matches the checksum published beside it. It
is not a signature: use `gh attestation verify` for who built it.

Each release also carries two SBOMs per target, a CycloneDX document of the
source dependency graph (`.cdx.json`) and an SPDX document read from the
shipped binary (`.spdx.json`), both attested; the Sigstore bundles
(`.sigstore.json`) and the provenance envelope (`.intoto.jsonl`) for offline
verification; and the dependency list embedded in the binary itself by
`cargo auditable`. The lane that produces them is
[`docs/release.md`](docs/release.md).
