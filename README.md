(#1036) |<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
(#1036) |<!-- SPDX-License-Identifier: BUSL-1.1 -->
(#1036) |<div align="center">
(#1036) |
(#1036) |<img src="assets/brand/ferrotask-lockup-auto.svg" alt="FerroTASK" width="290">
(#1036) |
(#1036) |**The task planning and decision support server for the openEHR platform, in pure Rust: what happens next.**
(#1036) |
(#1036) |[What it implements](#what-it-implements) ·
(#1036) |[Quick start](#quick-start) ·
(#1036) |[Deploy it](#deploy-it) ·
(#1036) |[Licence](#licence)
(#1036) |
(#1036) |<!-- scripts/checks/conformance.sh renders the block below from committed data; CI holds it under --check. -->
(#1036) |<!-- badges:begin -->
(#1036) |**Project**<br>
(#1036) |[![Release](https://img.shields.io/github/v/release/FerroHEALTH/FerroTASK?sort=semver&logo=github&label=release)](https://github.com/FerroHEALTH/FerroTASK/releases/latest)
(#1036) |[![CI](https://img.shields.io/github/actions/workflow/status/FerroHEALTH/FerroTASK/ci.yml?branch=main&logo=githubactions&logoColor=white&label=CI)](https://github.com/FerroHEALTH/FerroTASK/actions/workflows/ci.yml)
(#1036) |[![License: BUSL-1.1](https://img.shields.io/badge/License-BUSL--1.1-blue?logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0ibm9uZSIgc3Ryb2tlPSIjZmZmIiBzdHJva2Utd2lkdGg9IjIiIHN0cm9rZS1saW5lY2FwPSJyb3VuZCIgc3Ryb2tlLWxpbmVqb2luPSJyb3VuZCIgZD0iTTEyIDN2MThNNyAyMWgxME00IDdoMTZNNCA3TDEgMTRhMyAzIDAgMCAwIDYgMFpNMjAgN2wtMyA3YTMgMyAwIDAgMCA2IDBaIi8%2BPC9zdmc%2B)](LICENSE)
(#1036) |[![GHCR](https://img.shields.io/badge/ghcr.io-ferrotask-2496ED?logo=docker&logoColor=white)](https://github.com/FerroHEALTH/FerroTASK/pkgs/container/ferrotask)
(#1036) |
(#1036) |**Quality and security**<br>
(#1036) |[![OpenSSF Scorecard](https://img.shields.io/ossf-scorecard/github.com/FerroHEALTH/FerroTASK?label=openssf%20scorecard&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0ibm9uZSIgc3Ryb2tlPSIjZmZmIiBzdHJva2Utd2lkdGg9IjIiIHN0cm9rZS1saW5lY2FwPSJyb3VuZCIgc3Ryb2tlLWxpbmVqb2luPSJyb3VuZCIgZD0iTTEyIDJsOCAzdjZjMCA1LTMuNSA5LjUtOCAxMS00LjUtMS41LTgtNi04LTExVjVaTTguNSAxMmwyLjUgMi41IDQuNS01Ii8%2BPC9zdmc%2B)](https://scorecard.dev/viewer/?uri=github.com/FerroHEALTH/FerroTASK)
(#1036) |[![Quality gate](https://img.shields.io/sonar/quality_gate/FerroHEALTH_FerroTASK?server=https%3A%2F%2Fsonarcloud.io&logo=sonarqubecloud&label=quality%20gate)](https://sonarcloud.io/summary/overall?id=FerroHEALTH_FerroTASK)
(#1036) |[![Coverage](https://img.shields.io/sonar/coverage/FerroHEALTH_FerroTASK?server=https%3A%2F%2Fsonarcloud.io&logo=sonarqubecloud&label=coverage)](https://sonarcloud.io/component_measures?id=FerroHEALTH_FerroTASK&metric=coverage)
(#1036) |[![CodeQL](https://img.shields.io/github/actions/workflow/status/FerroHEALTH/FerroTASK/codeql.yml?branch=main&logo=github&label=CodeQL)](https://github.com/FerroHEALTH/FerroTASK/actions/workflows/codeql.yml)
(#1036) |[![Signed releases](https://img.shields.io/badge/releases-signed-brightgreen?logo=github)](docs/release.md#the-legs)
(#1036) |[![SLSA Build L3](https://slsa.dev/images/gh-badge-level3.svg)](docs/release.md#the-legs)
(#1036) |[![perf gate](https://img.shields.io/github/actions/workflow/status/FerroHEALTH/FerroTASK/perf.yml?branch=main&logo=githubactions&logoColor=white&label=perf%20gate)](https://github.com/FerroHEALTH/FerroTASK/actions/workflows/perf.yml)
(#1036) |
(#1036) |**Standards**<br>
(#1036) |[![openEHR EL](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fspec-el.json)](docs/specs/lang/PROVENANCE.md)
(#1036) |[![openEHR ITS-REST](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fspec-its-rest.json)](docs/specs/its-rest/PROVENANCE.md)
(#1036) |[![CDS Hooks](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fspec-cds-hooks.json)](docs/specs/cds-hooks/PROVENANCE.md)
(#1036) |[![FHIR terminology](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fspec-fhir-terminology.json)](docs/VERSIONS.md#specifications-without-a-vendored-tree)
(#1036) |
(#1036) |**Specification errata**<br>
(#1036) |[![Open errata](https://img.shields.io/github/issues/FerroHEALTH/FerroTASK/errata?logo=github&label=errata)](https://github.com/FerroHEALTH/FerroTASK/issues?q=is%3Aissue%20is%3Aopen%20label%3Aerrata)
(#1036) |
(#1036) |<sub>Self-tested and self-assessed; none is a certification.</sub><br>
(#1036) |**Conformance**<br>
(#1036) |[![TP cases](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Ftp-cases.json)](conformance/tp-cases/pass-list.txt)
(#1036) |[![CDS cases](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fcds-cases.json)](conformance/cds-cases/pass-list.txt)
(#1036) |
(#1036) |**Performance**<br>
(#1036) |[![History append p99](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-history.json)](conformance/bench/history.json)
(#1036) |[![Head checkpoint](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-checkpoint.json)](conformance/bench/history.json)
(#1036) |[![Segment delete](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-segment-delete.json)](conformance/bench/history.json)
(#1036) |[![Change feed lag p99](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-feed-lag.json)](conformance/bench/change.json)
(#1036) |[![Change poll p99](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-change-poll.json)](conformance/bench/change.json)
(#1036) |[![Timer burst lag p99](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-timer-lag.json)](conformance/bench/core.json)
(#1036) |[![Timer claims](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-timer-claims.json)](conformance/bench/core.json)
(#1036) |[![Bytes per execution](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-execution-bytes.json)](conformance/bench/definition.json)
(#1036) |[![Activation p99](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-activation.json)](conformance/bench/definition.json)
(#1036) |[![Decision record storage](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-record-storage.json)](conformance/bench/evaluation.json)
(#1036) |[![Allocations per evaluation](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fbench-evaluation-allocations.json)](conformance/bench/evaluation.json)
(#1036) |
(#1036) |**Security and compliance**<br>
(#1036) |[![EHDS](https://img.shields.io/badge/EHDS-design%20record-blue?logo=europeanunion&labelColor=003399&logoColor=FFCC00)](docs/architecture.md#133-ehds)
(#1036) |[![CRA](https://img.shields.io/badge/CRA-design%20record-blue?logo=europeanunion&labelColor=003399&logoColor=FFCC00)](docs/architecture.md#136-cra-and-the-dutch-standards)
(#1036) |[![Post-quantum safe uses](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fpost-quantum.json)](docs/post-quantum.md)
(#1036) |<!-- badges:end -->
(#1036) |
(#1036) |</div>
(#1036) |
(#1036) |## What FerroTASK is
(#1036) |
(#1036) |A health record says what has happened to a patient. A care pathway says
(#1036) |what should happen next, who does it, and what to decide when a result
(#1036) |comes in. That second half often lives in paper protocols, in a workflow
(#1036) |engine that does not know the record, or in code written for one hospital.
(#1036) |
(#1036) |FerroTASK runs that half, in pure Rust. It executes work plans written to
(#1036) |FerroHEALTH's Task Planning 2.0.0 draft: which tasks are due, who performs
(#1036) |them, what happens when one is done, skipped or overdue. It evaluates
(#1036) |decision modules written to FerroHEALTH's CDS 3.0.0 draft and returns their
(#1036) |outputs, actions and cards, to a plan or to an EPD over CDS Hooks. Both
(#1036) |drafts (`docs/drafts/`) read the patient's data by archetype and template
(#1036) |path, so FerroTASK reads from and commits to any openEHR CDR it reaches over
(#1036) |ITS-REST and keeps no clinical record of its own.
(#1036) |
(#1036) |Every plan and module is a definition file a clinical team writes, a
(#1036) |clinical approver approves and an administrator deploys; FerroTASK checks
(#1036) |each one against the draft's conformance rules when it loads it. An engine
(#1036) |action that writes to the record without a person needs its own grant, a
(#1036) |CDR that binds the service identity by every EHDS Art 8 restriction, and a
(#1036) |switch that is off by default.
(#1036) |
(#1036) |It is for hospitals and regions that keep records in openEHR and want care pathways
(#1036) |and decision support to run over them, and for vendors of openEHR worklists and apps.
(#1036) |
(#1036) |## What it implements
(#1036) |
(#1036) || Lane | Specifications | What it does | Status |
(#1036) ||---|---|---|---|
(#1036) || Work plans | Task Planning 2.0.0 draft | Loads, approves and deploys work plans, runs their executions with tasks, groups, repeats, timers, holds and proposals, and keeps a hash-chained history of every event | built |
(#1036) || Rules in plans | Task Planning 2.0.0 draft, openEHR Expression Language | Evaluates a plan's conditions against the patient's data and calls decision modules for its decisions | built |
(#1036) || Decision modules | CDS 3.0.0 draft | Loads, approves, deploys and evaluates decision modules through the decision service (evaluation, trigger, discovery and feedback, with the composition being edited as a draft input), keeping a result and its decision record when it is asked for, emits a card or an action, or is acted on, with a value-free explanation view | built |
(#1036) || Decision-time cards | HL7 CDS Hooks 2.0.1 | A CDS Hooks adapter onto the decision service, one service per hook binding of a deployment, with cards rendered from a module's outputs and feedback recorded | built |
(#1036) || The record | openEHR ITS-REST 1.1.0 | Reads by stored AQL, learns of changes from the CDR's change feed or an AQL poll, and commits each result as a contribution | built |
(#1036) || The worklist | Task Planning 2.0.0 draft | Who may claim, start and finish which task: filtered for each caller, held to the EHRs the caller's own token reads in the CDR, paged by a keyset continuation | built |
(#1036) || The operator API | none (FerroHEALTH's own design) | Reads the running work plan executions, their records and their history for an operator, with an access record of every instance view, and the deployments, the work queues, each commit point waiting in `commit pending` or `held` with its CDR status, refusal class and request id, the acceptance and override counts per decision module and the audit of operator actions, each list sorted by a key of its own closed set, with no patient identifier or clinical value in any answer; its documents, the artefact answers of the REST API and the runtime settings schemas are the `ferrotask-operator-api` crate | built |
(#1036) || The console | none (FerroHEALTH's own design) | The `ferrotask-console` binary on FerroUI, in two areas, with no patient data on any page. Definitions: an operator signs in and reads the artefacts with their approvals, grants and load report, and a work plan as its plan graph. Operations: the work plan executions with their states over the plan graph, and their history, settings changes proposed, approved, refused and withdrawn, the operator role named at first start, halts set and lifted, held commit points released or discarded, the deployments with the automation policy, the work queues with the scheduler and the waiting commit points, the acceptance and override rates and the audit of operator actions. Planned: authoring in the definitions area, where an author opens the console by SMART standalone or EHR launch (#1063) and writes, validates and saves work plans, task definitions and decision modules (#1036), and the plan definition graph (#88) | built |
(#1036) |
(#1036) |The REST API is an openEHR ITS-REST binding under `/ferrotask/rest/openehr/v1`:
(#1036) |49 resources, one address each, and 62 operations, described by its
(#1036) |[OpenAPI 3.1 document](app/ferrotask-server/openapi.json). The operator API is served under
(#1036) |`/ferrotask/operator/v1`, described by [its own document](app/ferrotask-server/openapi-operator.json). CDS Hooks is served under `/cds-services`.
(#1036) |
(#1036) |The text comes in three layers. The [Task Planning](docs/drafts/proc/openehr_proc.adoc)
(#1036) |and [CDS](docs/drafts/cds/openehr_cds.adoc) drafts state the model and its semantics, written
(#1036) |for the openEHR community to adopt (PROC Release-1.7.0 is RETIRED). The
(#1036) |[governance profile](docs/governance/ferrohealth_governance_profile.adoc) is FerroHEALTH's policy over
(#1036) |the drafts' hooks, and [`docs/architecture.md`](docs/architecture.md) records how FerroTASK builds each rule.
(#1036) |A gap FerroTASK found in a text is an [`errata`](https://github.com/FerroHEALTH/FerroTASK/issues?q=label%3Aerrata) issue.
(#1036) |
(#1036) |## Quick start
(#1036) |
(#1036) |The quickstart runs the published image beside PostgreSQL 19 over verified
(#1036) |TLS 1.3. You need Docker Compose 2.23.1 or newer and `curl`, and no
(#1036) |checkout. Every release attaches it as one self-contained `compose.yaml`:
(#1036) |
(#1036) |```sh
(#1036) |curl -fsSLO https://github.com/FerroHEALTH/FerroTASK/releases/latest/download/compose.yaml
(#1036) |```
(#1036) |
(#1036) |Make the secret files the header of `compose.yaml` lists (the database
(#1036) |passwords and URLs, and the three journal keys with their certificates),
(#1036) |then start the server and ask for readiness:
(#1036) |
(#1036) |```sh
(#1036) |docker compose up --wait
(#1036) |curl http://localhost:8080/health/readiness
(#1036) |```
(#1036) |
(#1036) |The `console` profile adds the console on port 3000, FerroSMART on 8081, Keycloak on 8180 and FerroEHR, the reference CDR, over TLS.
(#1036) |`ferrotask config check` validates a configuration without starting the
(#1036) |server. The bootstrap file holds what a process needs before it reaches its
(#1036) |store; every other setting is a runtime setting changed through the API
(#1036) |([`docs/architecture.md`](docs/architecture.md) section 25.11).
(#1036) |
(#1036) |## Deploy it
(#1036) |
(#1036) |Every release publishes, from one signed tag:
(#1036) |
(#1036) |- the server and console images, `ghcr.io/ferrohealth/ferrotask` and
(#1036) |  `ferrotask-console`, for `linux/amd64` and `linux/arm64` on distroless static;
(#1036) |- the `ferrotask` and `ferrotask-console` binaries for both architectures,
(#1036) |  static musl and glibc builds, with their SBOMs and SLSA Build Level 3
(#1036) |  provenance, and the quickstart `compose.yaml` on the
(#1036) |  [GitHub release](https://github.com/FerroHEALTH/FerroTASK/releases).
(#1036) |
(#1036) |The server runs beside an openEHR CDR over ITS-REST 1.1.0, a SMART App
(#1036) |Launch 2.2.0 authorization server, a FHIR terminology server for
(#1036) |subsumption tests, PostgreSQL 18 or 19, and an append-only sink for its
(#1036) |signed journal. [`docs/deployment.md`](docs/deployment.md) covers the
(#1036) |service identity and the grants it needs on the CDR, the scope each route
(#1036) |needs, and what works against a CDR other than FerroEHR, the reference CDR.
(#1036) |[`docs/backup-and-restore.md`](docs/backup-and-restore.md) covers backups
(#1036) |and the restore.
(#1036) |
(#1036) |## Security and conformance
(#1036) |
(#1036) |- **Who may call it:** the REST API is a SMART App Launch 2.2.0 resource
(#1036) |  server, and a call made for a person reaches the CDR under a token
(#1036) |  exchanged for that person. A CDS client signs its own JWT, as CDS Hooks
(#1036) |  2.0.1 describes.
(#1036) |- **How it fails:** a failure from the CDR is reported with its status and
(#1036) |  request id, never turned into an empty answer.
(#1036) |- **What it records:** every execution event goes into a hash-chained,
(#1036) |  signed history, and every control-plane change into a journal published
(#1036) |  outside the database.
(#1036) |- **What you install:** every release is signed and carries an SBOM and
(#1036) |  SLSA Build Level 3 provenance, and every scan finding an OpenVEX
(#1036) |  judgement ([`security/vex/`](security/vex/)).
(#1036) |- **Conformance:** the TP and CDS case badges above link to their pass
(#1036) |  lists, one or more cases per conformance rule of each draft.
(#1036) |
(#1036) |Each release carries security fixes for at least five years, shipped in the
(#1036) |newest release only; the [security policy](SECURITY.md) states the support
(#1036) |period and how to report a vulnerability. The source is public and every
(#1036) |feature is in this repository; there is no paid edition with extra
(#1036) |functions.
(#1036) |
(#1036) |## Crates
(#1036) |
(#1036) |None published yet. The workspace crates carry version 0.0.0 until their first publish;
(#1036) |any library FerroTASK publishes is listed here with its crates.io and docs.rs badges.
(#1036) |
(#1036) |## Part of FerroHEALTH
(#1036) |
(#1036) |FerroTASK is one of the [FerroHEALTH](https://ferrohealth.eu/) servers.
(#1036) |Each does one job and reaches the others only over published standards:
(#1036) |FerroEHR stores the record, FerroBRIDGE translates it to FHIR and the OMOP
(#1036) |research model, FerroFED connects records across organisations and borders,
(#1036) |FerroPIX matches patient identities, FerroTERM serves the code systems,
(#1036) |FerroSMART issues the access tokens, and FerroTASK runs what happens next.
(#1036) |FerroTASK works with any openEHR CDR that speaks ITS-REST.
(#1036) |
(#1036) |## Documentation
(#1036) |
(#1036) |- [Architecture](docs/architecture.md), the design of record, and the
(#1036) |  [Task Planning](docs/drafts/proc/) and [CDS](docs/drafts/cds/) drafts
(#1036) |- [Deploying FerroTASK](docs/deployment.md),
(#1036) |  [backup and restore](docs/backup-and-restore.md) and the
(#1036) |  [post-quantum inventory](docs/post-quantum.md)
(#1036) |- [Releases](docs/release.md), the [changelog](CHANGELOG.md) and the
(#1036) |  [GitHub releases](https://github.com/FerroHEALTH/FerroTASK/releases)
(#1036) |- The [FerroHEALTH book](https://ferrohealth.eu/docs/) for what the family
(#1036) |  shares; the FerroTASK book is planned at <https://ferrotask.eu/>
(#1036) |
(#1036) |## Support and contributing
(#1036) |
(#1036) |- [Support](SUPPORT.md), the [security policy](SECURITY.md) and the [maintainers](MAINTAINERS.md)
(#1036) |- [Contributing](CONTRIBUTING.md), [code of conduct](CODE_OF_CONDUCT.md)
(#1036) |  and [governance](GOVERNANCE.md)
(#1036) |
(#1036) |## Licence
(#1036) |
(#1036) |Business Source License 1.1 ([LICENSE](LICENSE)): free outside production
(#1036) |and for non-commercial production use, a commercial licence from Cadasto
(#1036) |B.V. for other production use, and Apache License 2.0 four years after each
(#1036) |version. The parameters that apply, the Licensor, the Licensed Work, the
(#1036) |Additional Use Grant and the Change Date, are in [LICENSE](LICENSE). The
(#1036) |brand assets under `assets/brand/` are part of the Licensed Work.
(#1036) |
(#1036) |[Cadasto B.V.](https://www.cadasto.com), the Licensor, handles the business
(#1036) |side, the commercial licence included: write to
(#1036) |[info@cadasto.com](mailto:info@cadasto.com). Technical questions go to the
(#1036) |maintainer named in [MAINTAINERS.md](MAINTAINERS.md). Contributions carry
(#1036) |the terms in [CONTRIBUTING.md](CONTRIBUTING.md#licensing-of-contributions).
