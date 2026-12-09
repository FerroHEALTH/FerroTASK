<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Post-market procedures

The working checklist for FerroTASK's side of the vulnerability procedure
that Cadasto B.V., the manufacturer of each tagged FerroTASK release, runs
for every FerroHEALTH product. The procedure itself (the channels, how a
report is classified, when an advisory's details may wait, the CRA Art 14
notification, reporting to the maintainer of an integrated component) is the
manufacturer's and is published in the FerroHEALTH book:
[Security](https://ferrohealth.eu/docs/security.html). The duties come from
Regulation (EU) 2024/2847, the Cyber Resilience Act, Art 13 and Annex I
Part II.

This file keeps the steps bound to this repository: its tracker, its
changelog and its release lane.

## Who does what in this repository

| Who | What |
|---|---|
| Cadasto B.V., the manufacturer | Receives reports at `security@cadasto.com`, decides whether a vulnerability is actively exploited, and signs every report to an authority (the FerroHEALTH procedure). |
| The maintainer | Reads FerroTASK's private vulnerability reports, the reports Cadasto B.V. forwards from `security@cadasto.com`, and the tracker; drafts the advisory, prepares the fixing release, and publishes the advisory with it. |

FerroTASK's channels are GitHub private vulnerability reporting on this
repository and `security@cadasto.com` with the subject "FerroTASK
vulnerability" ([`SECURITY.md`](../SECURITY.md)). An emailed report gets a
draft security advisory on this repository on receipt, exactly as a private
GitHub report does.

## The support period

Cadasto B.V. publishes security fixes for at least five years after each
release (Art 13(8)) and ships them only in the newest release (Art 13(10)).
`scripts/release/plan.sh notes` appends the support period to each release's
notes with the month and year it ends, five years from the date of the
release's changelog heading (Art 13(19)); `plan.sh support-end <date>` prints
that month on its own. A published release and its assets are never deleted
or modified, so each security update stays available for the longer of ten
years and the rest of the support period (Art 13(9)).

## A fixed vulnerability's advisory

Every fixed vulnerability in FerroTASK gets a GitHub security advisory on
this repository, published with the release that fixes it: one in FerroTASK's
own code, and one for a dependency or base-image fix that changes what a
shipped artefact contains or how it behaves. A dependency finding that an
OpenVEX statement under `security/vex/` shows does not affect the artefact
gets no advisory; the changelog entry names that statement's path instead.

1. **On the report or the finding:** open a draft advisory on this
   repository. It is private, and it is the record until publication.
2. **Ship the fix** as a security-only patch release. If a functional change
   has to ride with it, open the release's `### Security` section with
   `Shipped with functional changes because: <reason>`
   (`.claude/rules/changelog.md`).
3. **The changelog entry** under `### Security` carries the advisory's `GHSA-`
   identifier; it lands as a `security` fragment under `changelog.d/`.
   `scripts/checks/changelog-security.sh` refuses an entry without one in CI,
   over `[Unreleased]` with every fragment folded in.
4. **Publish the advisory** in the same hour as the GitHub release, and
   request a CVE through it where the vulnerability warrants one.

## Vulnerabilities in integrated components

A vulnerability the maintainer confirms in a component FerroTASK integrates
(a Rust crate, a family crate, the container base image) is reported upstream
as the FerroHEALTH procedure says (CRA Art 13(6)). For a family crate the
channel is the owning repository's `SECURITY.md`. For any other Rust crate it
is that crate's `SECURITY.md` or private vulnerability reporting on its
repository, then a RustSec advisory (`rustsec/advisory-db`) once it can be
public, so that `cargo audit` and `cargo deny` users see it. FerroTASK's own
side is handled like any other vulnerability: a draft advisory and a fixing
release when FerroTASK is affected, or an OpenVEX statement when it is not.

The `upstream-report` label on this tracker is for defects in the
specifications FerroTASK implements, not for component vulnerabilities.
