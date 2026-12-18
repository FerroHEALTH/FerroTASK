<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->
<div align="center">

<img src="assets/brand/ferrotask-lockup-auto.svg" alt="FerroTASK" width="290">

**The task planning and decision support server for the openEHR platform, in pure Rust: what happens next.**

[What it implements](#what-it-implements) ·
[Quick start](#quick-start) ·
[Deploy it](#deploy-it) ·
[Licence](#licence)

<!-- scripts/checks/conformance.sh renders the block below from committed data; CI holds it under --check. -->
<!-- badges:begin -->
**Project**<br>
[![Release](https://img.shields.io/github/v/release/FerroHEALTH/FerroTASK?sort=semver&logo=github&label=release)](https://github.com/FerroHEALTH/FerroTASK/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/FerroHEALTH/FerroTASK/ci.yml?branch=main&logo=githubactions&logoColor=white&label=CI)](https://github.com/FerroHEALTH/FerroTASK/actions/workflows/ci.yml)
[![License: BUSL-1.1](https://img.shields.io/badge/License-BUSL--1.1-blue?logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0ibm9uZSIgc3Ryb2tlPSIjZmZmIiBzdHJva2Utd2lkdGg9IjIiIHN0cm9rZS1saW5lY2FwPSJyb3VuZCIgc3Ryb2tlLWxpbmVqb2luPSJyb3VuZCIgZD0iTTEyIDN2MThNNyAyMWgxME00IDdoMTZNNCA3TDEgMTRhMyAzIDAgMCAwIDYgMFpNMjAgN2wtMyA3YTMgMyAwIDAgMCA2IDBaIi8%2BPC9zdmc%2B)](LICENSE)
[![GHCR](https://img.shields.io/badge/ghcr.io-ferrotask-2496ED?logo=docker&logoColor=white)](https://github.com/FerroHEALTH/FerroTASK/pkgs/container/ferrotask)

**Quality and security**<br>
[![OpenSSF Scorecard](https://img.shields.io/ossf-scorecard/github.com/FerroHEALTH/FerroTASK?label=openssf%20scorecard&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0ibm9uZSIgc3Ryb2tlPSIjZmZmIiBzdHJva2Utd2lkdGg9IjIiIHN0cm9rZS1saW5lY2FwPSJyb3VuZCIgc3Ryb2tlLWxpbmVqb2luPSJyb3VuZCIgZD0iTTEyIDJsOCAzdjZjMCA1LTMuNSA5LjUtOCAxMS00LjUtMS41LTgtNi04LTExVjVaTTguNSAxMmwyLjUgMi41IDQuNS01Ii8%2BPC9zdmc%2B)](https://scorecard.dev/viewer/?uri=github.com/FerroHEALTH/FerroTASK)
[![Quality gate](https://img.shields.io/sonar/quality_gate/FerroHEALTH_FerroTASK?server=https%3A%2F%2Fsonarcloud.io&logo=sonarqubecloud&label=quality%20gate)](https://sonarcloud.io/summary/overall?id=FerroHEALTH_FerroTASK)
[![Coverage](https://img.shields.io/sonar/coverage/FerroHEALTH_FerroTASK?server=https%3A%2F%2Fsonarcloud.io&logo=sonarqubecloud&label=coverage)](https://sonarcloud.io/component_measures?id=FerroHEALTH_FerroTASK&metric=coverage)
[![CodeQL](https://img.shields.io/github/actions/workflow/status/FerroHEALTH/FerroTASK/codeql.yml?branch=main&logo=github&label=CodeQL)](https://github.com/FerroHEALTH/FerroTASK/actions/workflows/codeql.yml)
[![Signed releases](https://img.shields.io/badge/releases-signed-brightgreen?logo=github)](docs/release.md#the-legs)
[![SLSA Build L3](https://slsa.dev/images/gh-badge-level3.svg)](docs/release.md#the-legs)
[![perf gate](https://img.shields.io/github/actions/workflow/status/FerroHEALTH/FerroTASK/perf.yml?branch=main&logo=githubactions&logoColor=white&label=perf%20gate)](https://github.com/FerroHEALTH/FerroTASK/actions/workflows/perf.yml)

**Standards**<br>
[![openEHR EL](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fspec-el.json)](docs/specs/lang/PROVENANCE.md)
[![openEHR ITS-REST](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fspec-its-rest.json)](docs/specs/its-rest/PROVENANCE.md)
[![CDS Hooks](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fspec-cds-hooks.json)](docs/specs/cds-hooks/PROVENANCE.md)
[![FHIR terminology](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fspec-fhir-terminology.json)](docs/VERSIONS.md#specifications-without-a-vendored-tree)

**Specification errata**<br>
[![Open errata](https://img.shields.io/github/issues/FerroHEALTH/FerroTASK/errata?logo=github&label=errata)](https://github.com/FerroHEALTH/FerroTASK/issues?q=is%3Aissue%20is%3Aopen%20label%3Aerrata)

<sub>Self-tested and self-assessed; none is a certification.</sub><br>
**Conformance**<br>
[![TP cases](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Ftp-cases.json)](conformance/tp-cases/pass-list.txt)
[![CDS cases](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fcds-cases.json)](conformance/cds-cases/pass-list.txt)

**Performance**<br>
[![History append p99](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-history.json)](conformance/bench/history.json)
[![Head checkpoint](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-checkpoint.json)](conformance/bench/history.json)
[![Segment delete](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-segment-delete.json)](conformance/bench/history.json)
[![Change feed lag p99](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-feed-lag.json)](conformance/bench/change.json)
[![Change poll p99](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-change-poll.json)](conformance/bench/change.json)
[![Timer burst lag p99](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-timer-lag.json)](conformance/bench/core.json)
[![Timer claims](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-timer-claims.json)](conformance/bench/core.json)
[![Bytes per execution](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-execution-bytes.json)](conformance/bench/definition.json)
[![Activation p99](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-activation.json)](conformance/bench/definition.json)
[![Decision record storage](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-record-storage.json)](conformance/bench/evaluation.json)
[![Allocations per evaluation](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-evaluation-allocations.json)](conformance/bench/evaluation.json)

**Security and compliance**<br>
[![EHDS](https://img.shields.io/badge/EHDS-design%20record-blue?logo=europeanunion&labelColor=003399&logoColor=FFCC00)](docs/architecture.md#133-ehds)
[![CRA](https://img.shields.io/badge/CRA-design%20record-blue?logo=europeanunion&labelColor=003399&logoColor=FFCC00)](docs/architecture.md#136-cra-and-the-dutch-standards)
[![Post-quantum safe uses](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fpost-quantum.json)](docs/post-quantum.md)
<!-- badges:end -->

</div>

## What FerroTASK is

A health record says what has happened to a patient. A care pathway says
what should happen next, who does it, and what to decide when a result
comes in. That second half often lives in paper protocols, in a workflow
engine that does not know the record, or in code written for one hospital.

FerroTASK runs that half, in pure Rust. It executes work plans written to
FerroHEALTH's Task Planning 2.0.0 draft: which tasks are due, who performs
them, what happens when one is done, skipped or overdue. It evaluates
decision modules written to FerroHEALTH's CDS 3.0.0 draft and returns their
outputs, actions and cards, to a plan or to an EPD over CDS Hooks. Both
drafts (`docs/drafts/`) read the patient's data by archetype and template
path, so FerroTASK reads from and commits to any openEHR CDR it reaches over
ITS-REST and keeps no clinical record of its own.

Every plan and module is a definition file a clinical team writes, a clinical approver approves
and an administrator deploys; FerroTASK checks each one against the draft's conformance rules
when it loads it. An engine action that writes to the record without a person needs its own grant,
a CDR that binds the service identity by every EHDS Art 8 restriction, and a switch off by default.

It is for hospitals and regions that keep records in openEHR and want care pathways
and decision support to run over them, and for vendors of openEHR worklists and apps.

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/console/instance-dark.png"><img src="docs/screenshots/console/instance.png" alt="The FerroTASK console: a running execution of the Task Planning draft's sepsis screening example, each task's state drawn over the plan graph"></picture>

## What it implements

| Lane | Specifications | What it does | Status |
|---|---|---|---|
| Work plans | Task Planning 2.0.0 draft | Loads, approves and deploys work plans, runs their executions with tasks, groups, repeats, timers, holds and proposals, and keeps a hash-chained history of every event | built |
| Rules in plans | Task Planning 2.0.0 draft, openEHR Expression Language | Evaluates a plan's conditions against the patient's data and calls decision modules for its decisions | built |
| Decision modules | CDS 3.0.0 draft | Loads, approves, deploys and evaluates decision modules through the decision service (evaluation, trigger, discovery and feedback, with the composition being edited as a draft input), keeping a result and its decision record when it is asked for, emits a card or an action, or is acted on, with a value-free explanation view | built |
| Decision-time cards | HL7 CDS Hooks 2.0.1 | A CDS Hooks adapter onto the decision service, one service per hook binding of a deployment, with cards rendered from a module's outputs and feedback recorded | built |
| The record | openEHR ITS-REST 1.1.0 | Reads by stored AQL, learns of changes from the CDR's change feed or an AQL poll, and commits each result as a contribution | built |
| The worklist | Task Planning 2.0.0 draft | Who may claim, start and finish which task: filtered for each caller, held to the EHRs the caller's own token reads in the CDR, paged by a keyset continuation | built |
| The operator API | none (FerroHEALTH's own design) | Reads the running work plan executions, those that need attention, their records and their history for an operator, with an access record of every instance view, and the counts of active, attention and ended executions, the deployments, the work queues, each commit point waiting in `commit pending` or `held` with its CDR status, refusal class and request id, the acceptance and override counts per decision module and the audit of operator actions, each list sorted by a key of its own closed set, with no patient identifier or clinical value in any answer; its documents, the artefact answers of the REST API and the runtime settings schemas are the `ferrotask-operator-api` crate | built |
| The console | none (FerroHEALTH's own design) | The `ferrotask-console` binary on FerroUI, in two areas, with no patient data on any page. A person signs in by SMART App Launch 2.2.0, standalone or from an EHR or portal, with no patient context. Definitions: an author with the `plan-` or `module-` scope and no operator role reads the artefacts with their approvals, grants and load report, sorted by upload time, identifier or kind, and a work plan as its plan graph in the Task Planning draft's notation: each item class, group, badge, repeat and tag, and the moves a person confirms. A task definition library finds the loaded task definitions by identifier or author and shows each one's role, instructions, inputs, what it records and the work plans that use it, read-only, with Edit as a new version starting the next development version. An artefact's page has the tabs Overview, Approvals, Automation and History (its other versions and its dated records) under a Next step card that names the one move its state allows and what that move needs; its More menu offers only the move to `rejected` or `deprecated` the state admits, confirmed in a dialog. A person loads it again as a new release candidate or development version, loads the published version a trusted signer made of a release candidate, approves a draft by confirming each action class, records or withdraws an automation grant, and retires an approved artefact with a reason and a risk reference, after which it stays readable and offers no move, approval or grant, each refusal shown with its code. Two loaded versions of one artefact compare, each change by its place with its earlier and later value, and the approval card links to the comparison with the last published version; the two plan graphs side by side with added and removed steps marked are planned. An author writes a work plan, a task definition or a decision module, or a new version of a loaded one, in forms over the draft's definition model, checks it by the dry run with each refusal drawn on its field with its code, and saves it. Operations: the work plan executions in tabs of those that need attention, the active, the ended and all, each counted, and an execution's page with a banner of what is overdue or failed, its run marks over the plan graph (the nine task states, "not reached", overdue, pending proposals, open holds and repeated items by place), its first events with a link to the whole history, and its records collapsed, settings changes proposed, approved, refused and withdrawn under the rules of who may change what, the operator role named at first start, the operations pages (queues, deployments, halts, rates and audit) under one sub-navigation, halts set in a halt dialog and lifted, the deployments with the automation policy and its switch, turned off at once or proposed on for a clinical approver, the work queues with the scheduler and the waiting commit points, a `commit pending` point retried now and the selected held points released or discarded with one reason once their halt is lifted, the acceptance and override rates as bars per decision module beside their table, and the audit of operator actions. | built |

The REST API is an openEHR ITS-REST binding under `/ferrotask/rest/openehr/v1`:
49 resources, one address each, and 62 operations, described by its
[OpenAPI 3.1 document](app/ferrotask-server/openapi.json). The operator API is served under
`/ferrotask/operator/v1`, described by [its own document](app/ferrotask-server/openapi-operator.json). CDS Hooks is served under `/cds-services`.

The text comes in three layers. The [Task Planning](docs/drafts/proc/openehr_proc.adoc)
and [CDS](docs/drafts/cds/openehr_cds.adoc) drafts state the model and its semantics, written
for the openEHR community to adopt (PROC Release-1.7.0 is RETIRED). The
[governance profile](docs/governance/ferrohealth_governance_profile.adoc) is FerroHEALTH's policy over
the drafts' hooks, and [`docs/architecture.md`](docs/architecture.md) records how FerroTASK builds each rule.
A gap FerroTASK found in a text is an [`errata`](https://github.com/FerroHEALTH/FerroTASK/issues?q=label%3Aerrata) issue.

## Quick start

The quickstart runs the published image beside PostgreSQL 19 over verified
TLS 1.3. You need Docker Compose 2.23.1 or newer and `curl`, and no
checkout. Every release attaches it as one self-contained `compose.yaml`:

```sh
curl -fsSLO https://github.com/FerroHEALTH/FerroTASK/releases/latest/download/compose.yaml
```

Make the secret files the header of `compose.yaml` lists (database
passwords and URLs, journal keys, the key-encryption, lookup and service
keys), then start the server and Blaze, its audit record repository:

```sh
docker compose up --wait
curl http://localhost:8080/health/readiness
```

The `family` profile adds the stack the REST API works against: the console on 3000, FerroSMART over TLS on 8081, Keycloak on 8180 and FerroEHR, the reference CDR, over TLS.
`ferrotask config check` validates a configuration without starting the
server. The bootstrap file holds what a process needs before it reaches its
store; every other setting is a runtime setting changed through the API
([`docs/architecture.md`](docs/architecture.md) section 25.11).

## Deploy it

Every release publishes, from one signed tag:

- the server and console images, `ghcr.io/ferrohealth/ferrotask` and
  `ferrotask-console`, for `linux/amd64` and `linux/arm64` on distroless static;
- the `ferrotask` and `ferrotask-console` binaries for both architectures,
  static musl and glibc builds, with their SBOMs and SLSA Build Level 3
  provenance, and the quickstart `compose.yaml` on the
  [GitHub release](https://github.com/FerroHEALTH/FerroTASK/releases).

The server runs beside an openEHR CDR over ITS-REST 1.1.0, a SMART App
Launch 2.2.0 authorization server, a FHIR terminology server for
subsumption tests, PostgreSQL 18 or 19, and an append-only sink for its
signed journal. [`docs/deployment.md`](docs/deployment.md) covers the
service identity and the grants it needs on the CDR, the scope each route
needs, and what works against a CDR other than FerroEHR, the reference CDR.
[`docs/backup-and-restore.md`](docs/backup-and-restore.md) covers backups
and the restore.

## Security and conformance

- **Who may call it:** the REST API is a SMART App Launch 2.2.0 resource
  server, and a call made for a person reaches the CDR under a token
  exchanged for that person. A CDS client signs its own JWT, as CDS Hooks
  2.0.1 describes.
- **How it fails:** a failure from the CDR is reported with its status and
  request id, never turned into an empty answer.
- **What it records:** every execution event goes into a hash-chained,
  signed history, and every control-plane change into a journal published
  outside the database.
- **What you install:** every release is signed and carries an SBOM and
  SLSA Build Level 3 provenance, and every scan finding an OpenVEX
  judgement ([`security/vex/`](security/vex/)).
- **Conformance:** the TP and CDS case badges above link to their pass
  lists, one or more cases per conformance rule of each draft.

Each release carries security fixes for at least five years, shipped in the
newest release only; the [security policy](SECURITY.md) states the support
period and how to report a vulnerability. The source is public and every
feature is in this repository; there is no paid edition with extra
functions.

## Crates

None published yet. The workspace crates carry version 0.0.0 until their first publish;
any library FerroTASK publishes is listed here with its crates.io and docs.rs badges.

## Part of FerroHEALTH

FerroTASK is one of the [FerroHEALTH](https://ferrohealth.eu/) servers.
Each does one job and reaches the others only over published standards:
FerroEHR stores the record, FerroBRIDGE translates it to FHIR and the OMOP
research model, FerroFED connects records across organisations and borders,
FerroPIX matches patient identities, FerroTERM serves the code systems,
FerroSMART issues the access tokens, and FerroTASK runs what happens next.
FerroTASK works with any openEHR CDR that speaks ITS-REST.

## Documentation

- [Architecture](docs/architecture.md), the design of record, and the
  [Task Planning](docs/drafts/proc/) and [CDS](docs/drafts/cds/) drafts
- [Deploying FerroTASK](docs/deployment.md),
  [backup and restore](docs/backup-and-restore.md) and the
  [post-quantum inventory](docs/post-quantum.md)
- [Releases](docs/release.md), the [changelog](CHANGELOG.md) and the
  [GitHub releases](https://github.com/FerroHEALTH/FerroTASK/releases)
- The [FerroHEALTH book](https://ferrohealth.eu/docs/) for what the family
  shares; the FerroTASK book is planned at <https://ferrotask.eu/>

## Support and contributing

- [Support](SUPPORT.md), the [security policy](SECURITY.md) and the [maintainers](MAINTAINERS.md)
- [Contributing](CONTRIBUTING.md), [code of conduct](CODE_OF_CONDUCT.md)
  and [governance](GOVERNANCE.md)

## Licence

Business Source License 1.1 ([LICENSE](LICENSE)): free outside production
and for non-commercial production use, a commercial licence from Cadasto
B.V. for other production use, and Apache License 2.0 four years after each
version. The parameters that apply, the Licensor, the Licensed Work, the
Additional Use Grant and the Change Date, are in [LICENSE](LICENSE). The
brand assets under `assets/brand/` are part of the Licensed Work.

[Cadasto B.V.](https://www.cadasto.com), the Licensor, handles the business
side, the commercial licence included: write to
[info@cadasto.com](mailto:info@cadasto.com). Technical questions go to the
maintainer named in [MAINTAINERS.md](MAINTAINERS.md). Contributions carry
the terms in [CONTRIBUTING.md](CONTRIBUTING.md#licensing-of-contributions).
