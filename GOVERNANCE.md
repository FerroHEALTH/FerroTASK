<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Governance

How decisions get made in FerroTASK, who makes them, and how that changes.

## Current structure: one maintainer

FerroTASK has a single maintainer ([MAINTAINERS.md](MAINTAINERS.md)) who holds
final say on every technical decision: what gets built, merged and released.
There is no steering committee and no vote.

Cadasto B.V. is the Licensor and copyright holder (`LICENSE`) and handles the
business side, the commercial licence included: write to
[info@cadasto.com](mailto:info@cadasto.com) or use
<https://www.cadasto.com/contact/>. The maintainer handles the technical side.

## The family is the first customer

FerroTASK is planned as one of the FerroHEALTH products, working against any
openEHR CDR over ITS-REST. A change that alters what a caller sends,
receives or must configure names that effect in its pull request and
changelog entry.

## Where decisions are recorded

| Kind of decision          | Where it lives                                                  |
|---------------------------|-----------------------------------------------------------------|
| What to build, and why    | the issue, with its acceptance criteria                         |
| How a behaviour works     | the pull request, citing the specification section              |
| The scope and the order   | `CLAUDE.md` and the milestones                                  |
| A release's contents      | its `CHANGELOG.md` section and its milestone                    |

## Becoming a maintainer

Sustained, reviewed contributions over several releases, a demonstrated grasp
of the specifications and the privacy bar, and the maintainer's invitation.
A new maintainer gains a row in [MAINTAINERS.md](MAINTAINERS.md) and, once
the repository has one, their handle in `.github/CODEOWNERS`.

## Changing this document

By pull request, merged by the maintainer.
