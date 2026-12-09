<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Security Policy

FerroTASK is the FerroHEALTH family's server for openEHR Task Planning and
GDL2, in its design phase. This document carries what is particular to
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

FerroTASK has no release yet. From the first release on, only the newest
release is supported. When a new release is published, every earlier release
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

In scope: the FerroTASK server, viewer and libraries in this repository, its
handling of task plans and guidelines, its build and release pipeline, and its
published artifacts.

Out of scope: a vulnerability in a third-party dependency with no
FerroTASK-specific impact (report those upstream), a vulnerability in the
openEHR CDR, the terminology server or another product a deployment points
FerroTASK at (report those to that project), and an issue that requires an
already-compromised host or a misconfiguration outside FerroTASK's control.
