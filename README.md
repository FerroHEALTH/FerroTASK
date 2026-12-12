<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->
<div align="center">

<img src="assets/brand/ferrotask-lockup-auto.svg" alt="FerroTASK" width="290">

**The task planning and decision support server for the openEHR platform, in pure Rust: what happens next.**

[What it will implement](#what-it-will-implement) ·
[Specification status](#specification-status) ·
[Quick start](#quick-start) ·
[Licence](#licence)

<!--
Badge plan. scripts/checks/conformance.sh renders the block below from
committed data and CI holds it under --check (every-measure-a-badge). It
adds each badge once its source exists: the TP cases with their pass list
(#66), the CDS cases with theirs (#584), the perf gate with its workflow
(#97), the release, GHCR, signed-release and SLSA badges with the first
released changelog section, and crates.io and docs.rs per crate past 0.0.0.
Docs joins when ferrotask.eu/docs is live (#92).
-->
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

**Security and compliance**<br>
[![EHDS](https://img.shields.io/badge/EHDS-design%20record-blue?logo=europeanunion&labelColor=003399&logoColor=FFCC00)](docs/architecture.md#133-ehds)
[![CRA](https://img.shields.io/badge/CRA-design%20record-blue?logo=europeanunion&labelColor=003399&logoColor=FFCC00)](docs/architecture.md#136-cra-and-the-dutch-standards)
[![Post-quantum safe uses](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FFerroHEALTH%2FFerroTASK%2Fmain%2Fconformance%2Fbadges%2Fpost-quantum.json)](docs/post-quantum.md)
<!-- badges:end -->

</div>

## What FerroTASK is

A health record says what has happened to a patient. A care pathway says
what should happen next, who does it, and what to decide when a result
comes in. Today that second half often lives in paper protocols, in a
workflow engine that does not know the record, or in code written for one
hospital.

FerroTASK runs that half, in pure Rust. It executes task plans written to
FerroHEALTH's Task Planning 2.0.0 draft and evaluates decision modules
written to its CDS 3.0.0 draft (`docs/drafts/`), which replace openEHR's
[Process (PROC)](https://specifications.openehr.org/releases/PROC/development)
Task Planning and the GDL2 language of its
[Clinical Decision Support (CDS)](https://specifications.openehr.org/releases/CDS/development)
component. Both read the patient's data by archetype and template path, so
FerroTASK reads from and commits to an openEHR CDR and holds no clinical
record of its own.

FerroTASK is being designed. This repository holds its licence, its brand,
its tracker, the specification texts it implements, and a Cargo workspace
with the family lint set, the execution store's PostgreSQL schema
(tables, database roles, verified TLS 1.3, and the post-quantum
OpenPGP signature and algorithm-id checks, and the per-EHR keys that
pseudonymise every subject identifier with erasure by crypto-shredding),
the append-only sink outside
the database that holds the published heads and the journal (a directory
on an append-only file system, or an S3 bucket with object lock in
compliance mode), the signed control-plane journal published to that sink
with its safe mode, fork resolution and replay, its task transitions in one
transaction, its hash-chained history of the PROC 2.0.0 draft's
execution events in segments of 10,000, and its retention by the runtime
`retention` setting, the signer's anchors and published head checkpoints
with the step that verifies them, the signed restore epoch and its
lost-instance record after a restore, and the `ferrotask` binary's shape (`serve` with its
health routes and journal publisher, `config check`, `healthcheck`,
`migrate`, `retention run`, `journal resolve-fork`, `anchor sign`,
`restore-anchor`, `restore-report`,
`verify`, `erasure run`, `erasure replay`, `erasure reconcile`, `erasure confirm`,
`erasure dismiss` and `keys rotate-lookup`), the engine's clock
port and the terminology port that answers a subsumption test through a
FHIR terminology server, the decision record, the EL expression check
of the CDS 3.0.0 and PROC 2.0.0 drafts (the profile, the names, the
temporal, quantity and interval forms and the types), the loader of
Task Planning 2.0.0 draft definitions with the draft's definition rules
D1 to D5 and D8, the
automation policy's checks at load, approval, run time, commit and dispatch,
the CDR port with its ITS-REST 1.1.0 adapter (subject to EHR id, AQL ad hoc
and stored, a composition at a version, an OPT, a contribution commit, each
failure typed with its status and request id) and a fixture adapter that
answers it from files, the per-artefact and global halt switches of a
recall that refuse every evaluation they hold, and the first routes of
the REST API, an openEHR ITS-REST binding under
`/ferrotask/rest/openehr/v1`, with their OpenAPI 3.1 document: loading,
validating and reading a Task Planning definition, deploying an approved
work plan and versioning its deployment, creating an execution under its
patient's EHR, activating it by a `POST` of its status event and reading
it with its history, and reading and moving a task under a strong
`If-Match`, explaining a decision record by reference, loading a decision
module, approving, retiring and moving an artefact and granting and
withdrawing A2b, each refusal in ITS-REST's error body, which `serve` mounts behind
the SMART resource server with each caller's CDR calls exchanged for that
caller, and no route serves an evaluation yet.
Everything below that
describes the server is planned, and the tracker records each decision as
it is made.

## What it will implement

| Lane | Specifications | What it will do | Status |
|---|---|---|---|
| Task plans | FerroHEALTH Task Planning 2.0.0 draft | Runs a plan for clinical work: which tasks are due, who performs them, and what happens when one is done, skipped or overdue | planned |
| Rules in plans | FerroHEALTH Task Planning 2.0.0 draft, openEHR Expression Language | Evaluates the conditions inside a task plan against the patient's data, and calls decision modules for its decisions | planned |
| Decision modules | FerroHEALTH CDS 3.0.0 draft | Evaluates a decision module against the patient's data and returns its outputs, actions and cards | planned |
| The record | openEHR ITS-REST | Reads the patient's data from the CDR and commits each result back to it, as any ITS-REST client does | planned |
| The viewer | none (FerroHEALTH's own design) | A server-drawn web viewer of plans, tasks and guideline results, built with FerroUI | planned |

The versions FerroTASK pins are in [`docs/VERSIONS.md`](docs/VERSIONS.md),
and the specification texts and example corpora it reads are vendored
verbatim under [`docs/specs/`](docs/specs/), each with its upstream licence
in a `PROVENANCE.md`. The examples are for development, tests and
demonstration only, never for clinical use. The way FerroTASK fills each
lane is the output of its design research, recorded on the tracker before
any code lands.

## Specification status

The openEHR Task Planning (TP) specifications, the core of what FerroTASK
executes, are not a live standard today. The Process component's
Release-1.7.0 documents are marked RETIRED, its development line is PAUSED,
which openEHR describes as "not recommended for new implementations", and
the normative text has not changed since Release-1.6.0. FerroTASK's
[architecture](docs/architecture.md) records which text it implements and
why, and the issues labelled
[`errata`](https://github.com/FerroHEALTH/FerroTASK/issues?q=label%3Aerrata)
are the implementation profile: every point where the EL text or another
openEHR text FerroTASK reads is silent, wrong or ambiguous, with what
FerroTASK does there. For Task Planning and decision support,
FerroTASK implements FerroHEALTH's PROC 2.0.0 and CDS 3.0.0
drafts (`docs/drafts/`), which replace PROC Release-1.7.0 and GDL2.

TP is published under CC BY-ND 3.0, like every openEHR specification, so
implementing it is permitted and publishing a modified copy of its text is
not. The openEHR Specifications Editorial Committee asked the Foundation
Board to move TP to CC0 so that others can develop it further, and the
community consultation on that change closed on 25 November 2026
([Task Planning specification licensing change](https://discourse.openehr.org/t/community-consultation-task-planning-specification-licensing-change/17430)).
The CIC Board decides at its December meeting, and the decision is pending.

## Quick start

There is no release yet. Each release will attach `compose.yaml`, a
self-contained quickstart: you download it with `curl`, create the six
secret files its header lists and run `docker compose up --wait`, with no
checkout of this repository. It starts the server image beside PostgreSQL
19, which serves TLS 1.3 alone and which every client verifies under a
development CA the file makes.

## Deploy it

Each release, from one signed tag, will publish the `ferrotask` server image
on GHCR for `linux/amd64` and `linux/arm64` on distroless static, the
binaries for both architectures (static musl and glibc builds) with their
SBOMs and SLSA Build Level 3 attestations, and the quickstart `compose.yaml`
on the GitHub release ([docs/release.md](docs/release.md)). The viewer image
follows with the viewer. The
server will run beside an openEHR CDR it reaches over ITS-REST.

FerroTASK learns what changed on the CDR from the reference CDR's change
feed, an extension of that CDR, where the deployment has one. Set
`[credentials.service_cdr]` and the `cdr` runtime setting's
`change_feed_reader`. On the reference CDR, the service identity's `AGENT`
needs a `read_change_feed` grant naming that reader, which `ferroehr
party-binding grant --issuer <issuer> --client-id <client> --operation
read_change_feed --element reader=<reader>` writes; `[authz.grants] allowed` must admit
`read_change_feed`, the identity's token asks for the scope
`__ferroehr.outbox`, and with `[authz.rbac]` on it needs the CDR's admin
role. The CDR's `[record.change_feed] retention` must be at least
FerroTASK's backup horizon plus a week; the default `42d` covers the
default 35 days. `ferrotask config check` repeats these requirements when
`[credentials.service_cdr]` is set.

The service identity authenticates by `private_key_jwt` with an ML-DSA-65
key (`assertion_key_file`; a classical key stops `config check` and the
start, and no client secret is taken), and over mutual TLS with a
certificate-bound token (RFC 8705) when `client_certificate_file` and
`client_key_file` are set. On a CDR with an assurance minimum, list it in the
CDR's `[[authz.strong_clients]]` with its issuer, client id,
`authentication = "private_key_jwt"` and, under mutual TLS,
`certificate_bound = true`. Without that entry every background read answers
`401`: the change lane applies nothing, backs off, reads on from its own
position, and the health document's `cdr_assurance` indicator names
`cdr_assurance_refused` with the status and the request id.

Background work (the change lane, and timer-driven and `STATE_TRIGGER`
evaluations) reads only under the service identity, never under a person's
token, and its reads are held to every EHDS Art 8 restriction on the EHR:
the CDR must bind a system caller by every restriction in force, whoever it
names, as the reference CDR does and declares with
`ferroehr-restriction-binds-system` in its SMART discovery document. A CDR
that exempts service clients from restrictions cannot run FerroTASK's
background work within Art 8. The identity asks for the least it needs:
`__ferroehr.outbox` for the change feed, or
`system/aql-eu.ferrotask::changes_since.s` and one
`system/composition-<template>.r` per watched template for the AQL poll.

Every engine commit runs under the service identity too, and on the
reference CDR it needs two grants beside the change feed's, each admitted
by `[authz.grants] allowed`:

- `commit_composition`, with the origin `relay` and a `facility` for each
  facility its plans commit for, since the CDR admits a system client's
  commit only under such a grant;
- `query_system_wide`, since the CDR counts a system client's `system/aql-*`
  scopes only under it, and FerroTASK registers and runs stored queries
  alone: the AQL poll, each data requirement's query and the commit key's
  lookup.

The CDR names the identity's `AGENT` as the committer of each engine
commit.

A2b, unattended clinical writes, runs only against a CDR that declares
`ferroehr-restriction-binds-system` in its SMART discovery document,
`{rest_root}/.well-known/smart-configuration`. The server starts without
waiting on the CDR, with A2b suspended; the service identity reads the
declaration at once and every `capability_interval_seconds`, and while it is
unread or missing every A2b action becomes an A2a proposal and the health
document's `cdr_declaration` indicator says why. Turning `unattended_clinical`
on is refused against a CDR that answered without the declaration.

A call made for a person reaches the CDR under a token exchanged for that
person (RFC 8693) at the CDR's authorization server. Set
`[credentials.onward]`, `ferrohealth-smart`'s onward table naming that
server and the CDR's audience; FerroTASK authenticates to it as the
`[credentials.service_cdr]` client with `private_key_jwt`. The scope it asks
for is the `cdr` runtime setting's `scope_ceiling`, and with no ceiling a
person's call reads nothing. A caller's token must come from that
authorization server, and a refused exchange is never retried under the
service identity.

Where the CDR has no feed, or no reader is set, FerroTASK polls with AQL
over `commit_audit/time_committed` through one stored query it registers,
`eu.ferrotask::changes_since`. The service identity's token then asks for
`system/aql-eu.ferrotask::changes_since.s` and
`system/composition-<template>.r` for each template the deployments
watch, never `composition-*`, so register those templates on the client
at the authorization server.

### Who may call the API

The REST API under `{base}/ferrotask/rest/openehr/v1` is a SMART App Launch 2.2.0 resource
server. Every request carries an access token of an authorization server
that `[auth]` names, one `[auth.issuer.<name>]` table each, with the audience
`[auth] public_url` unless the table names its own. The token must verify
with ML-DSA-44, ML-DSA-65 or ML-DSA-87: `post_quantum_only` is on unless you
set it to `false`, for an authorization server that cannot sign ML-DSA, and
then the classical algorithms are admitted beside ML-DSA. A request without
a valid token gets `401` with the bearer challenge, a token without the
route's scope or role `403`, and a token whose issuer's key set cannot be
read `503`, each in ITS-REST's error body with its `openehr_proc` or
`openehr_cds` code. With no issuer configured, every API
route answers `401`, while the health routes stay open.

Each route needs a SMART on openEHR scope, `<compartment>/<family>-<id>.<permissions>`
(the `smart_app_launch` draft of openEHR ITS-REST, Scopes), with the
families the PROC 2.0.0 and CDS 3.0.0 drafts' chapters "REST binding (ITS)"
add: `plan-`, `execution-` and `task-` over a work plan's `DEFINITION_ID`,
`module-` and `evaluation-` over a `MODULE_ID`, and `admin-` over a
governance area. The id is a pattern as for templates, so
`user/task-org.example::*.u` moves the tasks of the `org.example`
definitions. A route checks the resource its path names at the guard, and
the record it touches, or the definition its body names, once the handler
has read it. A `patient/` scope counts only for a token of the issuer
`[credentials.onward]` exchanges at the CDR, and then only on a record of
its `ehrId`, never on one without an EHR; a bare `system/execution-*` or
`system/task-*` counts only for a client the `systems` runtime setting
names. Register the scopes on each client at the authorization server. A
route no row names is refused. The table gives the `user/` scope that grants
each route for every resource:

| Method | Route | Scope | Resource | Who, beside the scope |
|---|---|---|---|---|
| `POST` | `/definition/proc` | `user/plan-*.c` | the record or body | any caller the scope admits |
| `POST` | `/definition/validation` | `user/plan-*.c` | the record or body | any caller the scope admits |
| `GET` | `/definition/proc/{definition_id}` | `user/plan-*.r` | the path's `definition_id` | any caller the scope admits |
| `GET` | `/definition/proc` | `user/plan-*.s` | every resource | any caller the scope admits |
| `GET` | `/definition/proc/{definition_id}/load_report` | `user/plan-*.r` | the path's `definition_id` | any caller the scope admits |
| `GET` | `/definition/proc/{definition_id}/approval` | `user/plan-*.r` | the path's `definition_id` | any caller the scope admits |
| `POST` | `/definition/proc/{definition_id}/approval` | `user/plan-*.u` | the path's `definition_id` | any caller the scope admits |
| `GET` | `/definition/proc/{definition_id}/approval/{row}` | `user/plan-*.r` | the path's `definition_id` | any caller the scope admits |
| `POST` | `/definition/proc/{definition_id}/retirement` | `user/plan-*.d` | the path's `definition_id` | any caller the scope admits |
| `GET` | `/definition/cds` | `user/module-*.s` | every resource | any caller the scope admits |
| `GET` | `/definition/cds/{module_id}/load_report` | `user/module-*.r` | the path's `module_id` | any caller the scope admits |
| `GET` | `/definition/cds/{module_id}/approval` | `user/module-*.r` | the path's `module_id` | any caller the scope admits |
| `POST` | `/definition/cds/{module_id}/approval` | `user/module-*.u` | the path's `module_id` | any caller the scope admits |
| `GET` | `/definition/cds/{module_id}/approval/{row}` | `user/module-*.r` | the path's `module_id` | any caller the scope admits |
| `POST` | `/definition/cds/{module_id}/retirement` | `user/module-*.d` | the path's `module_id` | any caller the scope admits |
| `PUT` | `/definition/proc/{definition_id}/lifecycle_state` | `user/plan-*.u` | the path's `definition_id` | any caller the scope admits |
| `POST` | `/definition/cds` | `user/module-*.c` | the record or body | any caller the scope admits |
| `GET` | `/definition/cds/{module_id}` | `user/module-*.r` | the path's `module_id` | any caller the scope admits |
| `GET` | `/definition/cds/{module_id}/automation_grant` | `user/module-*.r` | the path's `module_id` | any caller the scope admits |
| `POST` | `/definition/cds/{module_id}/automation_grant` | `user/module-*.u` | the path's `module_id` | any caller the scope admits |
| `GET` | `/definition/cds/{module_id}/automation_grant/{grant}` | `user/module-*.r` | the path's `module_id` | any caller the scope admits |
| `DELETE` | `/definition/cds/{module_id}/automation_grant/{grant}` | `user/module-*.d` | the path's `module_id` | any caller the scope admits |
| `POST` | `/deployment` | `user/plan-*.u` | the record or body | any caller the scope admits |
| `GET` | `/deployment/{deployment_id}` | `user/plan-*.r` | the record or body | any caller the scope admits |
| `PUT` | `/deployment/{deployment_id}` | `user/plan-*.u` | the record or body | any caller the scope admits |
| `POST` | `/ehr/{ehr_id}/work_plan_execution` | `user/execution-*.c` | the record or body | any caller the scope admits |
| `POST` | `/work_plan_execution` | `user/execution-*.c` | the record or body | any caller the scope admits |
| `GET` | `/work_plan_execution/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `GET` | `/ehr/{ehr_id}/work_plan_execution/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `POST` | `/work_plan_execution/{uid}/status` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `GET` | `/work_plan_execution/{uid}/history` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `GET` | `/work_plan_execution/{uid}/history/{sequence}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `GET` | `/task_execution/{uid}` | `user/task-*.r` | the record or body | any caller the scope admits |
| `GET` | `/ehr/{ehr_id}/task_execution/{uid}` | `user/task-*.r` | the record or body | any caller the scope admits |
| `POST` | `/task_execution/{uid}/transition` | `user/task-*.u` | the record or body | any caller the scope admits |
| `PUT` | `/work_plan_execution/{uid}` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `POST` | `/work_plan_execution/{uid}/notification` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `GET` | `/work_plan_execution` | `user/execution-*.s` | every resource | any caller the scope admits |
| `GET` | `/ehr/{ehr_id}/work_plan_execution` | `user/execution-*.s` | every resource | any caller the scope admits |
| `POST` | `/work_plan_execution/query` | `user/execution-*.s` | every resource | any caller the scope admits |
| `GET` | `/population` | `user/execution-*.s` | every resource | any caller the scope admits |
| `POST` | `/population` | `user/execution-*.s` | every resource | any caller the scope admits |
| `GET` | `/task_plan_execution/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `GET` | `/history_segment/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `GET` | `/group_execution/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `POST` | `/group_execution/{uid}/discretionary_item` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `POST` | `/group_execution/{uid}/branch_choice` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `GET` | `/proposal/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `POST` | `/proposal/{uid}/decision` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `POST` | `/change_set` | `user/execution-*.u` | the record or body | any caller the scope admits |
| `GET` | `/change_set/{uid}` | `user/execution-*.r` | the record or body | any caller the scope admits |
| `POST` | `/task_execution/{uid}/allocation` | `user/task-*.u` | the record or body | any caller the scope admits |
| `POST` | `/task_execution` | `user/task-*.c` | the record or body | any caller the scope admits |
| `PUT` | `/task_execution/{uid}/priority` | `user/task-*.u` | the record or body | any caller the scope admits |
| `DELETE` | `/task_execution/{uid}/priority` | `user/task-*.u` | the record or body | any caller the scope admits |
| `PUT` | `/task_execution/{uid}/business_status` | `user/task-*.u` | the record or body | any caller the scope admits |
| `GET` | `/hold/{uid}` | `user/task-*.r` | the record or body | any caller the scope admits |
| `POST` | `/hold/{uid}/acknowledgement` | `user/task-*.u` | the record or body | any caller the scope admits |
| `GET` | `/worklist` | `user/task-*.s` | every resource | any caller the scope admits |
| `POST` | `/worklist` | `user/task-*.s` | every resource | any caller the scope admits |
| `POST` | `/callback_notification` | `user/task-*.u` | every resource | any caller the scope admits |
| `GET` | `/decision_record/{uid}` | `user/evaluation-*.r` | the record or body | any caller the scope admits |
| `POST` | `/ehr/{ehr_id}/evaluation` | `user/evaluation-*.c` | the record or body | any caller the scope admits; the route is planned (#764) |
| `GET` | `/setting` | `user/admin-setting.s` | the area `setting` | an administrator, a clinical approver or the privacy officer |
| `GET` | `/setting/{group}` | `user/admin-setting.r` | the area `setting` | an administrator, a clinical approver or the privacy officer |
| `POST` | `/setting/{group}/change_request` | `user/admin-setting.c` | the area `setting` | an administrator, a clinical approver or the privacy officer |
| `GET` | `/change_request` | `user/admin-change_request.s` | the area `change_request` | an administrator, a clinical approver or the privacy officer |
| `GET` | `/change_request/{id}` | `user/admin-change_request.r` | the area `change_request` | an administrator, a clinical approver or the privacy officer |
| `POST` | `/change_request/{id}/decision` | `user/admin-change_request.u` | the area `change_request` | an administrator, a clinical approver or the privacy officer |
| `DELETE` | `/change_request/{id}` | `user/admin-change_request.d` | the area `change_request` | an administrator, a clinical approver or the privacy officer |
| `GET` | `/halt` | `user/admin-halt.s` | the area `halt` | an administrator or a clinical approver |
| `POST` | `/halt` | `user/admin-halt.c` | the area `halt` | an administrator or a clinical approver |
| `GET` | `/halt/{id}` | `user/admin-halt.r` | the area `halt` | an administrator or a clinical approver |
| `DELETE` | `/halt/{id}` | `user/admin-halt.d` | the area `halt` | an administrator or a clinical approver |
| `GET` | `/held_commit` | `user/admin-halt.s` | the area `halt` | an administrator or a clinical approver |
| `POST` | `/held_commit/{commit_id}/decision` | `user/admin-halt.u` | the area `halt` | an administrator or a clinical approver |
| `POST` | `/subscription` | `user/admin-subscription.c` | the area `subscription` | any caller the scope admits |
| `GET` | `/subscription/{uid}` | `user/admin-subscription.r` | the area `subscription` | any caller the scope admits |
| `DELETE` | `/subscription/{uid}` | `user/admin-subscription.d` | the area `subscription` | any caller the scope admits |
| `GET` | `/safe_mode` | `user/admin-safe_mode.r` | the area `safe_mode` | an administrator or a clinical approver |
| `DELETE` | `/safe_mode` | `user/admin-safe_mode.d` | the area `safe_mode` | an administrator or a clinical approver |

The roles come from the token's `roles`, `groups` or `entitlements` claim
(RFC 9068 §2.2.3.1). `[auth] administrator_claim` names the administrator's
role; the `roles` runtime setting names the clinical approver, the privacy
officer, the operator and the reviewing role, and a change to it applies
from the next request.

A CDS client calls the CDS Hooks service with its own signed JWT (CDS Hooks
2.0.1, Trusting CDS Clients). List each trusted client in the `cds_clients`
runtime setting by its `iss`, with its `jku` allow-list or the `jwks_uri` of
the key set it handed over, and set `[auth] public_url`, which every JWT's
`aud` names. A JWT is signed ES384, RS384 or ML-DSA, and each `jti` is
accepted once across every replica.

## CDR compatibility

FerroTASK speaks ITS-REST 1.1.0 to its CDR. CI runs every end-to-end suite
against the reference CDR, FerroEHR. A second lane,
`.github/workflows/e2e-ehrbase.yml`, runs the same ITS-REST suites against
EHRbase at its newest release: 2.40.0 today, on the preconfigured
PostgreSQL its README names, pinned by digest in
[`docs/VERSIONS.md`](docs/VERSIONS.md) and moved by Dependabot when EHRbase
publishes a release. That lane is informational and gates no merge.

FerroTASK runs against EHRbase only once EHRbase resolves the deviations
below. Each is an upstream report on this tracker, and each test that meets
one runs under an expected-failure marker naming the report, which fails as
"now passes" once EHRbase resolves it.

- [#655](https://github.com/FerroHEALTH/FerroTASK/issues/655): a stored query's `ResultSet.name` carries the version, outside the `QueryName` format `[{namespace}::]{query-name}` (ITS-REST 1.1.0 Query API, `ResultSet`), so no stored query answer reads: no data requirement reads and no commit key is looked up.
- [#656](https://github.com/FerroHEALTH/FerroTASK/issues/656): a contribution whose `audit` is the `UPDATE_AUDIT` clients are asked to send is refused `400` (ITS-REST 1.1.0 EHR API, `contribution_create`), so no engine result is committed.
- [#657](https://github.com/FerroHEALTH/FerroTASK/issues/657): an `EHR` answer has no `ehr_access` (ITS-REST 1.1.0 EHR API, `Ehr`; RM 1.1.0 `EHR.ehr_access` 1..1), so no subject resolves to its EHR.
- [#654](https://github.com/FerroHEALTH/FerroTASK/issues/654): `v/commit_audit/time_committed/value` on a `VERSION` is refused in `WHERE` and `ORDER BY` (ITS-REST 1.1.0 Query API; AQL 1.1.0 sections 3.13.3 and 3.13.5), so the AQL change poll does not run.
- [#651](https://github.com/FerroHEALTH/FerroTASK/issues/651): an operational template without a `description` is refused (ITS-REST 1.1.0 Definition API; BASE 1.2.0 `AUTHORED_RESOURCE.description` 0..1).
- [#652](https://github.com/FerroHEALTH/FerroTASK/issues/652): a subject namespace with a `.` or `=` is refused (ITS-REST 1.1.0 EHR API, `ehr_create`; BASE 1.2.0 `OBJECT_REF.namespace`).
- [#653](https://github.com/FerroHEALTH/FerroTASK/issues/653): concurrent first `POST /ehr` calls for distinct subjects answer `409` (ITS-REST 1.1.0 EHR API, `409_EHR`).

What works against EHRbase 2.40.0 today: uploading and fetching an ADL 1.4
operational template that has a description, compiling a data requirement
against the template the CDR serves, creating an EHR, and committing a
composition in canonical JSON and reading it back at its version with its
RM release unchanged.

What degrades by design on any CDR without the reference CDR's extensions:
there is no change feed, so the change lane polls with AQL; there is no
`ferroehr-restriction-binds-system` declaration, so A2b stays suspended and
the health document's `cdr_declaration` indicator says why; and there is no
EHR existence check, so `ferrotask erasure reconcile` reports that the CDR
has none and raises no candidate.

EHDS Art 8: EHRbase's documentation, its
[Security page](https://docs.ehrbase.org/docs/EHRbase/Explore/Security) and
the "Authentication Types" section of its
[README at v2.40.0](https://github.com/ehrbase/ehrbase/blob/v2.40.0/README.md),
describes authentication (none, HTTP Basic or OAuth 2.0) and a role per API
group (openEHR, admin, management). It names no per-EHR access restriction
and is silent on whether a system or service client is bound by one.
EHRbase therefore declares no binding of a system caller, FerroTASK's
background reads on it cannot be held to Art 8, and A2b stays suspended
against it.

## Security and conformance

Planned, as across the FerroHEALTH family:

- **Who may call it:** SMART App Launch 2 access tokens, checked on every
  request.
- **How it fails:** a failure from the CDR is reported with its status,
  never turned into an empty answer.
- **What you install:** signed releases with an SBOM, SLSA Build Level 3
  provenance and an OpenVEX judgement for every scan finding.
- **Conformance:** a badge per measured specification corpus, each linking
  its pass list.

Each release will carry security fixes for at least five years, shipped in
the newest release only, with the end month in its release notes; the
[security policy](SECURITY.md) states the support period and how to report a
vulnerability.

The source is public and every feature will be in this repository; there is
no paid edition with extra functions.

## Crates

None published yet. Any library FerroTASK publishes is listed here with its
crates.io and docs.rs badges.

## Part of FerroHEALTH

FerroTASK is the planned task planning server of the
[FerroHEALTH](https://ferrohealth.eu/) family. Each server does one job and
reaches the others only over published standards: FerroEHR stores the
record, FerroBRIDGE translates it to FHIR and the OMOP research model,
FerroFED connects records across organisations and borders, FerroPIX
matches patient identities, FerroTERM serves the code systems, and
FerroSMART issues the access tokens. FerroTASK will run what happens next,
against any openEHR CDR that speaks ITS-REST.

## Documentation

- The FerroTASK book is planned at <https://ferrotask.eu/>.
- [The FerroHEALTH book](https://ferrohealth.eu/docs/) covers what the
  family shares.
- The [tracker](https://github.com/FerroHEALTH/FerroTASK/issues) is the
  record of the design and the build.

## Support and contributing

- [Support](SUPPORT.md), the [security policy](SECURITY.md) and the
  [maintainers](MAINTAINERS.md)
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
side of FerroTASK, the commercial licence included: write to
[info@cadasto.com](mailto:info@cadasto.com) or use
[cadasto.com/contact](https://www.cadasto.com/contact/). Technical questions
go to the maintainer named in [MAINTAINERS.md](MAINTAINERS.md).

Contributions carry the terms in
[CONTRIBUTING.md](CONTRIBUTING.md#licensing-of-contributions): you keep your
copyright, and you grant the Licensor the relicensing right that keeps the
work one work under one licensor. There is no separate agreement to sign.
