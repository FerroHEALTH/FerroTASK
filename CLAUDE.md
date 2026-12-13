<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# CLAUDE.md

**FerroTASK** is the FerroHEALTH family's task planning and decision support
server for openEHR, in pure Rust. It is planned to execute task plans written
to FerroHEALTH's Task Planning 2.0.0 draft and evaluate guidelines written to
its CDS 3.0.0 draft (`docs/drafts/`), which replace PROC Release-1.7.0 and
GDL2 2.0.1 by the owner decision of 2026-12-10. Both read the patient's data by archetype and
template path, so FerroTASK reads from and commits to an openEHR CDR over the
ITS-REST API and holds no clinical record of its own. A server-drawn viewer
on FerroUI is planned beside the server. Every other product reaches it, and
it reaches every other product, only over a published protocol
(`.claude/memory/family-architecture.md`).

FerroTASK in prose, `ferrotask` in identifiers. Its site is `ferrotask.eu`.

## Status: the design phase

FerroTASK is in its design phase. The repository holds the licence, the
brand, the tracker, this working discipline, the CI tier that needs no
Rust, the vendored specification texts and example corpora, and the Cargo
workspace with the family lint set, a `ferrotask-engine` that holds its
clock and CDR ports, the CDR port's ITS-REST adapter in
`ferrotask-cdr`, the execution store's schema in
`ferrotask-store`, the `ferrotask` binary's shape in `ferrotask-server` with
the CDS terminology adapter, and the `ferrotask-testkit` with its container
gate, clock sidecars and fixture CDR adapter. No artefact
language has a reader yet: the readers for the two drafts are planned.

- **`docs/architecture.md` is the design of record. Read it first.** It is
  the output of the research pass of 2026-12-09 (issue #16), amended by
  #21, and records each decision with its ground: the Task Planning text
  FerroTASK implements, the pins, the models, EL through `openehr-lang`,
  the execution store, the CDR port, the automation policy, the API and CDS
  Hooks, the operator console with no patient data, the regulatory frame,
  the family crates FerroTASK reuses (section 24), the build order, the
  upstream reports and the owner calls. Where a specification is silent,
  the document names the decision as FerroTASK's own; keep that labelling
  in code and docs.
- **Nothing is scaffolded before its issues are filed.** The workspace, each
  crate and each lane lands through its own issue, after the architecture of
  record says where it goes (`.claude/memory/owner-work-style.md`).
- **Reuse the family's published crates, never duplicate them.** A need an
  `openehr-*`, `ferrohealth-*`, FerroAUDIT or FerroBRIDGE crate covers is met
  through that crate; a gap in one is an issue on its owning repository
  (`docs/architecture.md` section 24).
- **The Task Planning specifications are not a live standard.** PROC
  Release-1.7.0 is RETIRED, the development line is PAUSED ("not
  recommended for new implementations"), and the normative text is
  unchanged since Release-1.6.0. They are CC BY-ND 3.0 like every openEHR
  specification: implementing them is permitted, publishing a modified copy
  of the text is not. FerroTASK implements FerroHEALTH's PROC 2.0.0 and
  CDS 3.0.0 drafts under `docs/drafts/` instead (`docs/architecture.md`
  section 2). The README's Specification status section tracks the
  licensing decision (`.claude/rules/spec-adherence.md`).

The build order is the milestones (`docs/architecture.md` section 18):
v0.0.1 the foundation, v0.0.2 the store and evaluation core, v0.0.3 the
execution store and journal, v0.0.4 the PROC 2.0.0 and CDS 3.0.0 engines
with the CDR round trip, v0.0.5 CDS Hooks and the worklist, v0.0.6 the
operator console and v0.1.0 the first stable release.

## Repo map

- The Cargo workspace (`docs/architecture.md` section 15): the root
  `Cargo.toml` with `resolver = "3"`, the family's `[workspace.lints]`
  tables and `[profile.release]` (unwind, overflow checks, line tables),
  copied from FerroPIX; `rust-toolchain.toml` and `rustfmt.toml` at the
  toolchain of `docs/VERSIONS.md`; `clippy.toml` with the test scoping and
  the banned APIs; `deny.toml`, the advisory, licence, ban and source gate;
  and `Cargo.lock`. Its members are `crates/ferrotask-engine`, the engine
  core with no I/O, holding its crates.io name at 0.0.0, with the clock
  port (`clock`), the one source of time an evaluation reads, the EL expression check of the CDS 3.0.0 and PROC 2.0.0 drafts
  (`expression`): `openehr-lang`'s parse and type check in a caller's
  scope with `DECISION_CONTEXT` and the RM 1.2 features behind it, and the
  profile, name, shadow, temporal, quantity and interval refusals of CDS
  master04 and master05, each with its byte offset, the one check both
  loaders call, the quantity comparison across units by UCUM through
  `ferrobridge-fhirpath`'s `ucum` module (`quantity`), the key an approval
  and a grant cover (`artefact`), the automation policy
  (`automation`) that classifies an artefact at load by each output's
  declared action class, RM class and trigger, refuses what the never-list
  forbids, records the approver's confirmed classes, enables an A2b grant
  only on its checks, decides each A2b action at run time from the grant,
  the switch, the CDR's declaration and the presence of every bound input,
  re-checks every entry at the commit point and every call at dispatch,
  judges whether a CDS output may act without a person by the draft's `A-`
  refusals (`unattended`), and holds the proposal a person confirms (its `boundary` test holds the core
  to no runtime, database or HTTP crate), and the CDR port (`cdr`): resolve
  a subject to its EHR id, answer whether its reader may read an EHR, register a stored AQL query and run one at its
  version (never ad hoc AQL), read a composition at a version, fetch an OPT and commit a contribution, with
  the `404` for the EHR answered as absent and no subject identifier or
  value in a `Debug` rendering, and the task lifecycle (`lifecycle`): the
  PROC 2.0.0 draft's closed transition table over the generated
  `TASK_STATE` and `TASK_TRANSITION`, each row admitting only the causes
  its "caused by" column names, the never-list over the engine's own
  moves, callbacks, retry and entered in error, with a typed refusal for
  every other move, allocation (`allocation`) beside it: `claim`,
  `release`, `assign` and `reassign`, each changing only the owner (and
  the state for the release of a started task) with its
  `ALLOCATION_EVENT` and the draft's refusals typed, the groups
  (`group`): the aggregate state of
  sequential, parallel and choice groups with the members a group's end
  closes, the choice of a branch by each `choice_kind` with its
  confirmation and override, and the admission and `STRUCTURE_EVENT` of a
  discretionary item, the decision call (`dispatch::decision`): one
  `EVALUATION_REQUEST` through the `DECISION_SERVICE` port, the status
  mapped onto the decision task, the outputs onto the call's variables and
  the result's `uid` kept, the execution operations (`execution`): `retry`
  of a terminal task and the end of a work plan execution by
  `cancel_execution`, `abandon_execution` or `replace_execution`,
  returning the changed records and their history events, the exits
  (`exit`): an exit's end of the unstarted work in its item's scope, the
  hold on a person's started task under `interrupting`, and the exited
  group or task plan settled in its outcome once its scope has no open
  task, the engine
  moves that wait for a person (`moves`): the confirmation rule at load,
  the `PROPOSAL` made, confirmed, rejected and withdrawn, and the `HOLD`
  opened on a person's started task and ended by acknowledgement, expiry
  or release, and the history model (`history`): every lifecycle move
  recorded as its `TASK_TRANSITION_EVENT` through the table, with the
  source its cause can have, and every other `EXECUTION_EVENT` admitted
  once its class invariants hold, and the phases (`phase`): the creation,
  activation and termination of a work plan execution, with item
  executions created only when reached, the focus (`focus`): a task's
  `focus` evaluated when its execution is created and a person's EHR
  resolved through the CDR port into `ehr_id`, failing the execution when
  it does not resolve, the parallel repeats (`repeat::instances`): every
  instance created when the repeat is reached, from `instances` or
  `max_count`, each list element bound to `instance_variable` and, with
  `instance_is_focus`, made the instance's focus, with the repeat's join
  by `join_count`, the sequential repeats (`repeat::sequential`): the
  next iteration created only when one ends and gated by `period` or
  `schedule`, each overrun slot recorded as `slot_skipped`, the timers a
  reached item arms (`arm`): each timer
  event of its `start` and `exit` and its timeout due in the execution's
  zone, the timeout's outcome on the open tasks of its item, the gate of
  a waiting task, `RELATED_TIMING`'s `earliest_start` and `due_time`
  with the check of a `before_*` relation, and the events that are no
  timers (`arm::events`): an `ITEM_EVENT` on a move or at arming, a
  notification its event's `from` admits, and a moved appointment's
  timers, and the patient (`patient`): the
  one EHR a task's entries belong to, its own or its nearest focused
  item's in a group-subject execution, with a commit or a callback's
  entries for another EHR refused; `crates/ferrotask-tp`,
  `crates/ferrotask-cds`, `crates/ferrotask-cds-hooks`,
  `crates/ferrotask-cdr`,
  `crates/ferrotask-store`, `app/ferrotask-server`
  and `tools/ferrotask-testkit`. Every other crate of section 15 joins through
  its own issue.
- `crates/ferrotask-tp`: the PROC 2.0.0 draft's definitions, holding its
  crates.io name at 0.0.0. `read` reads a `WORK_PLAN` or `TASK_DEFINITION`
  from canonical JSON onto `openehr-proc`'s `draft::proc_2_0` model,
  refusing every member the model does not define with its JSON pointer;
  `id` reads a `DEFINITION_ID` and a CDS `MODULE_ID` by their grammars;
  `rules` checks the definition rules D1 to D5 of the draft's Conformance
  chapter, each refusal naming its rule, its invariant and its JSON pointer,
  through the ports of `source` (the loaded definitions, the loaded CDS
  modules and the engine's expression check, `ProcExpressions`); `library`
  is the loaded set, each version immutable and keyed by its SHA-256
  content hash, with the lifecycle moves of D8; `template` loads the ADL2
  archetypes and templates of definitions through `openehr-adl`, validated
  against the RM extended by the draft's class table (`PROC_RM`) and each
  template compiled to its OPT2, and a definition naming a template is
  held to it through `openehr-adl`'s instance check (D7, `rules::template`
  over the `TemplateCheck` port). Its `conformance` test runs FerroTASK's
  PROC 2.0.0 cases under `conformance/tp-cases/cases/` (one or more per
  rule of the draft's Conformance chapter, our own JSON format over the
  worked example) and holds them to `conformance/tp-cases/pass-list.txt`,
  where a rule whose engine part has not landed is a `pending` line naming
  its issue; `FERROTASK_PASS_LIST=write` rewrites the list. `rules` also
  checks D6, every decision call and library expression against the
  signature of the module it names, and a case's `decide` step evaluates a
  decision call against a stubbed service (E22).
- `crates/ferrotask-cds`: the CDS 3.0.0 decision module loader, never
  published and with no I/O. `read` reads a module's JSON form onto the
  generated `openehr-cds` draft model and holds it to its one serialised
  form; `canonical` is the RFC 8785 canonical form and its SHA-256 and
  SHA3-512 digests; `trust` is the deployment's keyring and the `openpgp`
  and `jws` signature checks; `artefact` holds the operational templates
  the caller fetched from the CDR with the bytes they were served as;
  `cell` reads decision table cells and decides overlap and completeness;
  `check` runs every load check of the draft's Conformance chapter, each
  refusal with its `L-` code and JSON pointer (`refusal`), typing every
  expression through `ferrotask-engine`'s EL check and compiling every
  data requirement through its `retrieve`; `set` is the loaded module set
  by complete identifier, the `ModuleSource` Task Planning reads, with
  each module's canonical bytes, resolved imports, typed expressions and
  compiled requirements, and the deployment check. Its `conformance` test
  runs FerroTASK's CDS 3.0.0 cases under `conformance/cds-cases/cases/`
  (the valid, invalid, request and automation sets of the draft's
  conformance suite, our own JSON format over the worked example) and
  holds them to `conformance/cds-cases/pass-list.txt` the way the TP
  cases are held. `render` renders the cards an evaluation emitted as CDS
  Hooks cards by master09's table, the detail's placeholders from the
  display forms `evaluate_rendering` returns beside the result.
- `crates/ferrotask-cds-hooks`: the CDS Hooks 2.0.1 wire types, holding
  its crates.io name at 0.0.0: `discovery`, `request` (the hook context
  with its FHIR R4 resources as `fhir-types` resources), `response` (cards
  with no `systemActions` member) and `feedback`.
- `crates/ferrotask-cdr`: the CDR port's ITS-REST 1.1.0 adapter over the
  generated `openehr-its` `rest-client`, never published. `adapter` reads
  the base URL from a `Location` on every call (the server's
  `cdr::location` over the `cdr` runtime setting), sends a fresh
  `X-Request-Id`, renews a credential the CDR refuses with `401` once, and
  speaks TLS 1.3 over the family provider (`client_tls`); `credentials` is
  the service identity's client credentials token through
  `ferrohealth-smart` and `ServiceCdr`, the adapter acting for it that
  every background lane takes; `onward` is a person's identity on every call, the
  token exchange through its onward client under the `cdr` setting's scope
  ceiling, never falling back to the service identity; `error` is the typed failure with the operation, the
  status, the refusal class and the request id, which keeps no error body,
  URL or engine message; `feed` is the reference CDR's change feed, an
  extension of that CDR (the engine's `change::ChangeFeed` port): a read
  after a position that moves nothing, read strictly into
  `change::ChangeEvent`s, a `404` as no grant naming the reader and a `410`
  with the oldest retained `seq`, and the acknowledgement. Its suite is
  `wiremock` contract tests per operation.
- `app/ferrotask-server`: the one binary, `ferrotask`, a thin `main.rs`
  over the library's run path on the FerroSYS crates: `ferrohealth-config`
  reads the tree (file, `FERROTASK__` environment, `--set`, `_file`
  secrets through `ferrohealth-secret`, `deny_unknown_fields`),
  `ferrohealth-telemetry` is the console, the request log by route template
  and the OTLP export, `ferrohealth-health` the readiness registry with the
  store as its indicator, and `ferrohealth-server` the stack, the listener,
  the bounded drain on `SIGTERM` and the `serve`, `config check` and
  `healthcheck` subcommands. `migrate` applies the store's migrations under
  the schema owner's credential (`store.owner_url_file`); `serve` connects
  as the application role only and reports the store not ready until every
  migration of its build is applied. `retention run` connects as the
  retention role (`store.retention_url_file`), reads the `retention`
  setting at each run and purges the anchored history past it
  (`retention`). The bootstrap file holds only what a
  process needs before it reaches its store (section 25.11): `[keys]` (the
  application journal key
  `journal_file`, which `ferrotask keys journal-key --role` makes, and
  `journal_certificates_file`, the three roles' certificates a restore's
  replay verifies against, which `ferrotask keys journal-certificates`
  writes) and `[auth]
  administrator_claim` beside the sections above. `settings` is every
  operational setting as a runtime setting in the store: the typed schema
  of the eleven groups with their safe defaults, validation with every
  failing field path, the rights per class, the service that commits each
  proposal, approval, refusal and withdrawal with its signed journal entry,
  the snapshot each replica reloads on `NOTIFY` and on a tick (the
  `settings` and `value_snapshots` readiness indicators and the
  `/health/info` facts read it), the seed and schema migrations
  `migrate` runs, and the settings document of an offline check.
  `journal` is each process's journal lane: its journal key, the sink of
  `[journal.sink]`, and the publisher pass with the check and the safe mode
  entry around it, which `serve` runs after each commit and on every
  publish interval and `migrate` and `journal resolve-fork` run before they
  exit; `serve` and `migrate` refuse to start without a journal key and a
  sink.
  `declaration` reads the CDR's declaration that it binds a system caller
  by every restriction from its discovery document under the service
  identity, at start and every `capability_interval_seconds`, which A2b
  and the `unattended_clinical` validation read, with its readiness
  indicator.
  `halt` is the halt service: the per-artefact and global switches of a
  recall, set and released by a clinical approver or an administrator,
  and the lift of safe mode.
  `change` is the change lane: with `[credentials.service_cdr]` it reads
  both feed domains every `poll_interval_seconds` as the `cdr` setting's
  `change_feed_reader`, applies each page with the position, then
  acknowledges it, journals the erasures a sink outage left pending, and
  hands each commit to `watch::Watches`, the store's `ChangeSink` over the
  watch index (#503), which names the archetypes of each changed
  composition's deployed template, finds the live watches of the event's
  EHR on them with one lookup, and records each match as a variable to
  read again; without a reader, or when the feed has no
  grant for it or lost events, it polls with the engine's one registered
  change query (`change::poll`) from the store's `poll` position, under a
  token for that query and exactly the watched templates, each query in
  one of the deployment's `poll_in_flight` slots (the store's
  `poll::slot`); `config check` states what the CDR needs.
  `limits` holds each CDS client and API client to the evaluations in
  flight the `limits` setting allows, read at each call, answering `503`
  with `Retry-After` over the bound; the REST API's evaluations are held
  inside the guard.
  `terminology` is the adapter of `ferrotask-cds`'s `TerminologyServer`
  port over FerroBRIDGE's `ferrobridge-term`: each CDS terminology function
  asked at the versions the module pins, with master07's not-a-member and
  failure readings; the `terminology` runtime setting holds the server
  alone.
  `evaluation` is the CDS 3.0.0 evaluation service: `evaluate` with the
  draft's request refusals, the EHR read through the caller's CDR port and
  the result kept as a sealed decision record, and `get_result` with the
  one `R-RESULT-UNKNOWN` for an unknown or unreadable `uid`. `artefact` is `ferrotask artefact check`: the OPT
  files `--template` names read with no CDR, under a `--settings` document
  or the store's settings, then each artefact file loaded in the order
  given: a PROC 2.0.0 definition through `ferrotask-tp` and the engine's
  expression check, a CDS 3.0.0 decision module through `ferrotask-cds`'s
  module set with the OPT files as its templates and the ML-DSA keys
  `--trust NAMESPACE=FILE` names as the trusted keys, each refusal printed
  with its rule or load code and JSON pointer, exiting 1 when a file is
  refused.
  `cdr` reads the CDR's base URL from the `cdr` runtime setting, and the
  `cdr` readiness indicator is degraded while none is set.
  `recovery` is the recovery lane that, in a safe mode whose restore epoch
  is written, replays the journal window from the sink against the three
  roles' journal certificates, reads the executions the restore lost from the CDR's commit
  keys, records the tasks done in the lost window, recomputes the timers
  from state once per safe mode, and the lines `ferrotask restore-report`
  prints.
  `callback` is `POST /callback_notification` behind the guard: a
  `CALLBACK_NOTIFICATION` from the system or organisation whose `client_id`
  the `systems` setting names, matched by its correlation id alone and
  accepted only from the dispatch's target, with a system task's output
  written as its commit point in the transaction that finishes the task.
  `deploy` deploys an approved artefact: it runs every deployment step
  against the CDR through the CDR port, then writes the deployment version
  with its journal entry, so a failed step leaves no current deployment.
  `usage_report` is the FerroPULSE installation report
  through `ferrohealth-usage-report` (`Product::Task`), behind the
  `[usage_report]` bootstrap switch: its closed `status` (the profile and
  the store's and the settings' readiness) and its request groups by route
  template, the request log feeding its window; its tests validate every
  report against FerroPULSE's envelope v2 schema, vendored under
  `tests/fixtures/ferropulse/` by `scripts/vendor/ferropulse-schemas.sh`.
  `audit` is the access record lane behind the `[audit]` bootstrap
  section (`docs/architecture.md` section 11.5): one EHDS Annex II 3.2
  record per access to patient data through `ehds-logging`, written as a
  BALP `AuditEvent`, spooled and sent over the ITI-20 ATX: FHIR Feed by
  `ihe-atna`; `audit::cdr::Recorded` records every CDR call that reaches
  patient data and refuses one whose record has no place, and
  `audit::step` records each halt, release, lift, erasure and runtime
  settings step naming who and why. A CDR identity is refused without `[audit]`.
  `api` is the REST API, the openEHR ITS-REST binding of the drafts'
  chapters "REST binding (ITS)" under `/ferrotask/rest/openehr/v1`
  (`docs/architecture.md` section 11.1): `routes` builds the router and
  its list of operations from one table, which `openapi.json` beside the
  crate describes and the `api` unit tests hold equal, each route a PROC
  2.0.0 draft operation on a class-named path over the store's executor
  for the `Principal` the `Admit` port gives (the person, their actor and
  the CDR port acting for them); `binding` the shared HTTP rules (strong
  `ETag` and `If-Match` by RFC 9110's strong comparison, `400` for a
  missing one, `Prefer`, `Location` only on `201`, `offset` and `fetch`,
  no client committer), `error` ITS-REST's error body with the
  `openehr_proc` and `openehr_cds` codes, and a sealed record answered
  only when the caller's CDR reads its EHR; `api::explanations` answers a
  decision record at `/decision_record/{uid}` by reference with no value
  (section 11.4); `api::approvals` and `api::grants` bind
  the approvals, retirements and A2b grants under each artefact's path;
  `api::settings` and `api::halts` bind the runtime settings
  with their change requests and the halts, held commit points and safe
  mode over the settings and halt services (sections 25.1, 25.10, 25.11); `api::onward`
  is the `Admit` `serve` mounts the routes with behind the SMART guard,
  exchanging each caller's token through `[credentials.onward]`; the
  routes of the other groups join with their issues.
  `hooks` is the CDS Service of CDS Hooks 2.0.1 (`docs/architecture.md`
  section 11.2): `catalog` the services the deployments of approved
  decision modules bind, loaded with the `[[keys.module_trust]]` keys,
  `answer` the status table, and the discovery and service routes, each
  call's client JWT checked by `smart::cds::CdsTrust`, its user acted for
  by `smart::user::CdsUsers`, its CDR calls recorded naming the client and
  the hook instance, and its result kept as a decision record with the
  card and suggestion UUIDs it issued (`ferrotask_store::hook`);
  `feedback` records CDS Hooks Feedback into the card's decision record,
  offers each action of an accepted suggestion once on the worklist of the
  clinician the card went to, and counts the acceptance and override rates
  per artefact (`ferrotask_store::hook::rates`); `evaluate` is the one
  evaluation of a deployed module both the hook route and `reevaluate`
  share. `reevaluate` evaluates the deployed A2b modules the store marked
  for new inputs (`ferrotask_store::reevaluation`, marked by the change
  lane and a trigger on `item_execution`) on each scheduler tick under the
  service identity, applies their `worklist_priority` outputs through
  `priority`, hands their `score` outputs to `score`, records each refusal
  code with the result and appends each act that ran to its decision
  record as an `UNATTENDED_ACT_RECORD` (section 10.1). `score` checks a
  score as `priority` checks a priority, builds the composition its
  `OUTPUT_TARGET` names, re-checks its entries (`Mode::Score`) and writes
  it as a commit point of the decision record, which the commit lane
  writes and whose act record it completes with the committed version
  (section 9.4).
- `crates/ferrotask-store`: the execution store of `docs/architecture.md`
  section 8 on PostgreSQL 18 or 19, never published. `transport` accepts only a
  `sslmode=verify-full` URL, judged by `ferrohealth-config`'s strict
  transport rule, and refuses a session the server does not
  report as TLS 1.3; `store` opens a role's pool and applies the
  per-purpose schema files under `migrations/` as the schema owner, under
  PostgreSQL's advisory lock; until v0.1.0 each file is edited in place and
  a database is recreated, never upgraded. The migrations create the tables of section
  8.1, the four group roles of section 8.5 (application, signer, retention,
  privacy) with their grants, the row-level policies that hold the
  retention role to anchored, expired, oldest-first history segments and
  the privacy role's deletes to the subject being erased, the approval
  refusals of section 10.2, and the algorithm ids of section 26: every
  signed table holds an RFC 9980 ML-DSA-65+Ed25519 OpenPGP v6 signature
  packet with its key's fingerprint, and every hash, HMAC index, sealed
  value and wrapped key names the one algorithm its check admits, and the
  `setting` table of section 25.11. `chain` is the history's hash chain,
  the one frame every writer and verifier hashes; `history` appends a row
  under the instance's append lock and verifies a chain from its origin or
  its newest anchor, and each work plan execution's PROC 2.0.0
  `EXECUTION_EVENT`s through `append_event`, numbered from 1 by the row,
  sealed under the subject's key where they name an EHR, in the draft's
  `HISTORY_SEGMENT`s of `history_segment`, which the anchors follow;
  `transition` applies a task transition or allocation, the state and
  owner with their version compare and events, a state change by its
  `TASK_TRANSITION_EVENT`, in one transaction; `moves` stores each
  proposal and hold step with its history events in the caller's
  transaction; `dispatch` records each dispatch with its correlation id and
  target, applies a callback to the open dispatch its id names, and closes
  a dispatch when its task ends; `retention` purges the
  history rows `history_expired` finds past the `retention` setting.
  `journal` writes a control-plane
  change's signed outbox entry and moves `journal_head` in the change's own
  transaction under the sequence lock, holding each entry type to its
  role's key and refusing all but a halt while the sink cannot be written;
  `journal::publish` appends the rows to the sink in sequence order and
  stops at a fork, `journal::check` tells a restore from a consistent
  store, `journal::fork` is the signer's `resolve-fork`, `journal::replay`
  applies a safe mode's replay window with its refusals, and
  `journal::segment` writes the segment anchor and state checkpoint and
  verifies the chain from the oldest remaining segment; `halt` writes and
  reads the halt switches, with safe mode holding the global halt;
  `settings` reads and appends the settings rows and notifies on commit;
  `feed` is FerroTASK's own position on the CDR's change feed: a page
  applied with its position in one transaction, its commits through the
  `ChangeSink` port and its `erase` events as erasure requests journalled
  under the application key, or `erase_event_pending` rows during a sink
  outage or in safe mode, which `journal_pending` journals later;
  `artefact` admits a new instance or evaluation only of an approved
  artefact, retires one with its signed journal entry and finds the A2b
  grant that may act, none once retired or withdrawn; `approval` approves,
  enables and withdraws a grant, and `lifecycle` records a definition's
  lifecycle move, each with its signed journal entry and its replay;
  `library` reads the stored artefacts,
  their approved OPT hashes and OPTs and an execution's definition for the
  REST API; `instance` materialises a plan
  instance, which keeps its artefact for life, and moves a patient to a
  newer version by terminate-and-restart. `deployment` reads whether an
  artefact may be deployed and writes each `deployment` version with its
  signed journal entry. `sink` is the published-head sink outside the
  database, a directory on an append-only file system or an S3 bucket
  with object lock in compliance mode; `anchor` is the signer role's
  segment anchors and head checkpoints over the `merkle` tree hash of
  RFC 6962, published under the sink lock; `restore` is the signer's
  `restore-anchor`, the signed restore epoch that supersedes the heads a
  restore lost and enters safe mode, and its lost-instance record, and
  `decision::lost_in_restore` answers a decision id of the lost window;
  `recovery` records the executions a restore lost, recomputes the timers
  once per safe mode, and builds the restore report; `rearm` derives one
  execution's timers again from its live scopes and records through
  `ferrotask_engine::arm::rederive` and arms them in place of the restored
  rows; `erasure_replay` is the privacy role's `erasure replay`, which
  re-applies a replay window's erasures, drains the queue and journals its
  completion; `verify` checks the chains,
  the anchors and the published heads; `seal` holds the per-EHR
  AES-256-GCM keys, their wrapping under the key-encryption key and the
  lookup keys' HMAC index; `subject` makes an EHR's key once under the
  subject-key locks and rotates the lookup key; `erasure` is the privacy
  role's erasure by crypto-shredding; `privacy` commits each privacy role
  erasure request, candidate decision and `erasure replay` completion
  with its entry under the privacy journal key; and `decision` writes
  each decision record as one history row in a chain of its own under
  the record's id, its body sealed under the subject's EHR key. Its suite
  runs against the testkit's PostgreSQL behind `FERROTASK_E2E=1`.
- `tools/ferrotask-testkit`: the test support, a path-only dev-dependency
  no shipped crate links (its `boundary` test holds that). `containers`
  starts PostgreSQL 19 (18 under `FERROTASK_E2E_POSTGRES=18`) and the
  reference CDR, or EHRbase under `FERROTASK_E2E_CDR=ehrbase`, behind
  `FERROTASK_E2E=1`,
  every image pinned by digest in `docs/VERSIONS.md` (the `pins` test) and
  every database reached over TLS 1.3 with the server verified under a
  certificate authority made per run (`tls`) and offering X25519MLKEM768
  first (`ssl_groups`). `clock` reads the clock
  sidecar of each corpus case under `conformance/<corpus>/clock/`, the
  instant and IANA zone the case runs at, with a fixed default and never
  the wall clock. `cdr` is the fixture CDR adapter,
  the CDR port answered from a directory of synthetic files (`cdr.toml`,
  compositions, templates and result sets) with every call logged. The
  corpus runners join it with their issues.
- `tools/forwarders`: the forwarder ratchet's detector, which parses the
  hand-written Rust with `syn` and lists each function whose whole body
  forwards to one other call, for `scripts/checks/forwarders.sh`; it
  depends on no workspace crate.
- `tools/ferrotask-bench`: the store benchmarks, never shipped.
  `ferrotask-bench history` times the store's own `history::append` at 1,
  1,000, 10,000 and 100,000 records, concurrent appends across 50,000
  executions and `history::verify()` of the long chain, against the
  testkit's PostgreSQL with synthetic data. It fails when append p99 grows
  more than 10 percent with length. The scheduled `bench-history.yml` runs
  it, and `conformance/bench/history.json` holds the committed results the
  README badge is generated from (#430). `ferrotask-bench change` seeds the
  testkit's reference CDR to 1,000, 10,000 and 50,000 compositions and, at
  each size, measures the change feed's lag from commit to applied event at
  100 commits a second through `serve`'s change lane, and the AQL poller's
  time per poll and rows per page. `bench-change.yml` runs it weekly, and
  `conformance/bench/change.json` holds its committed results; the trigger
  fan-out measures are listed as pending on the watch index (#503) and the
  execution records (#57) (#431). `ferrotask-bench core` runs `serve`'s
  scheduler as two replicas over one store of 50,000 executions and 500,000
  armed timers: a burst of 5,000 timers due in one second (claim rate and
  lag), a second burst with one replica killed halfway that fails the run
  unless each timer fired exactly once, and leaves of scopes holding 1, 100
  and 1,000 armed timers. `bench-core.yml` runs it weekly and
  `conformance/bench/core.json` holds its results; the transition, callback
  and worklist measures are listed as pending on #57, #83 and #80 (#429). `ferrotask-bench definition` generates
  PROC 2.0.0 work plans of link depth 1 to 64 and fan-out 1 and 8, linked by
  reference (flat task plans and `SUB_PLAN_TASK`) and by nesting
  (`TASK_GROUP`s), loads each through `ferrotask-tp`, creates and activates
  its executions through the store's executor with their rows and bytes,
  and activates 50,000 executions of a reference definition.
  `bench-definition.yml` runs it weekly and `conformance/bench/definition.json`
  holds its results (#428).
- `README.md` and the community set: `CONTRIBUTING.md`, `SECURITY.md`,
  `SUPPORT.md`, `CODE_OF_CONDUCT.md`, `GOVERNANCE.md`, `MAINTAINERS.md`,
  with `LICENSE` and `NOTICE`.
- `assets/brand/`: the icon and `tokens.css` (emerald), part of the Licensed
  Work; the lockups follow with the brand set.
- `CHANGELOG.md` and `changelog.d/`: Keep a Changelog 1.1.0, fed by
  fragments (`changelog.d/README.md`, `.claude/rules/changelog.md`).
- `docs/VERSIONS.md`: the pin matrix, the single source of truth for every
  version pin, held by `scripts/checks/versions.sh`: the corpora with their
  tree digests, the specifications without a vendored tree and the family
  crates.
- `docs/post-quantum.md` and `conformance/post-quantum.tsv`: the
  post-quantum inventory of `docs/architecture.md` section 26, every
  cryptographic use with its algorithm, whether it is safe, the standard of
  its post-quantum form and its location and test; `scripts/checks/conformance.sh`
  renders the page's table and the README badge from the file and holds
  every named location to the tree.
- `docs/specs/`: the vendored corpora, each verbatim at its pin with a
  `PROVENANCE.md` that records its licence statements and the sha256 of
  every file: the LANG (the EL text) and ITS-REST texts. A correction is a patch,
  `docs/specs/<corpus>/patches/<issue>-<slug>.patch`, never an edit
  (`docs/architecture.md` section 14.1). The issues labelled `errata` are
  the one record of every defect, contradiction and silence and of
  FerroTASK's decision on it; no errata or profile file is kept. FerroTASK keeps no
  copy of the EL grammar, which lives in `openehr-lang`.
- `scripts/vendor/`: `apply-patches.sh`, which applies each corpus's
  zero-context patches, in issue-number order, to an ignored copy under
  `target/specs-patched/`,
  and one fetch script per corpus over
  `scripts/vendor/lib/corpus.sh`, which downloads the pinned commit and
  refuses a tree whose digest (`scripts/lib/tree-digest.sh`) differs from
  its pin.
- `scripts/gh/`: the tracker helpers. `fields.sh` (type, priority, effort,
  and `new` to file an issue with all three), `rel.sh` (sub-issue and
  dependency edges), `labels.sh` (the label set) and `project.sh` (a stub:
  there is no roadmap board).
- `scripts/watch/tp-republication.sh`: the weekly Task Planning republication
  watcher of `docs/architecture.md` section 2.1, run by
  `.github/workflows/tp-republication-watcher.yml`. It reads the PROC tags, the
  licence statements at the head of the default branch and the consultation
  topic, files one issue per signal, and has a `--self-test` that the guard
  tier runs.
- `scripts/checks/`: the guards that need no Rust, each with `--self-test`:
  `comment-style.sh`, `conflict-markers.sh`, `changelog-guard.sh`,
  `changelog-structure.sh`, `changelog-security.sh`,
  `changelog-released.sh`, `todo-issues.sh`, `versions.sh` (the pin matrix,
  the digest and licence statements of every vendored tree, and the SPDX
  header of every first-party file), `corpus-isolation.sh` (no corpus
  reachable from the server's build), `errata.sh` (every patch named by an
  existing `errata` issue, its header, zero context, and each patch applied
  to the pinned text), `writing-style.sh`, `bash-compat.sh`,
  `test-timing.sh` (no engine-crate test sleeps or reads the clock),
  the three ratchets that fail a rise and pass a fall (#818):
  `duplication.sh` (jscpd over the hand-written tree against
  `duplication.count`), `forwarders.sh` (the functions that only forward,
  listed by `tools/forwarders`, against `forwarders.count`) and
  `file-length.sh` (the 1,000-line cap with `file-length-allow.txt`),
  lowered on `main` by `.github/workflows/ratchet-tighten.yml`,
  `generated-files.sh` (one banner, the attribute and a registered
  generator in `generated.list` for every generated file, changed only with
  its generator), `one-form.sh` (no serde or clap alias), `design-record.sh`
  (no review history in `docs/`, no markdown errata record), `ci-gates.sh`
  (every job feeds `conclusion`, the functional jobs run in the merge
  queue), and `affected.sh`, which reads the packages a change reaches for
  the Rust tier of CI.
  `vex-coverage.sh`, `vex-advisories.sh`, `vex-reachability.sh` and
  `advisory-exceptions.sh` hold the OpenVEX lane (`security/vex/`).
  `usage-report-off.sh` holds every launcher of the server in a test lane
  to the usage report's off switch, with the family's sibling checks in
  `scripts/lib/usage-report-siblings.sh`, FerroEHR's reference copy carried
  verbatim.
  `scripts/release/` is the release lane's half (`docs/release.md`):
  `changelog.sh` checks and assembles the fragments, `plan.sh` is the list
  of release facts the `plan` job and `preflight.sh` run, with the notes
  and the support period's end month, `milestone.sh` refuses a tag whose
  milestone holds an open item and closes it after the release,
  `build.sh` is the revision, packaging, SBOM and staging the release and
  its rehearsal share (the build names its commit as `FERROTASK_GIT_SHA`,
  the usage report's `git_sha`, and the packaging refuses a binary that
  does not carry it), and `install-trivy.sh` installs the pinned Trivy;
  `scripts/security/` generates the VEX document and replays the image
  scan; `scripts/lib/guard-args.sh` is the guards' shared argument reader.
- The release lane (`docs/release.md`, adopted from FerroBRIDGE):
  `release.yml`, dormant until a `v*` tag, with the reusable
  `release-build.yml` and `release-image.yml` (SLSA Build Level 3),
  `scan-and-tag.yml` and the weekly `image-scan.yml`, and
  `release-dry-run.yml`, the rehearsal `ci.yml` calls for a change that
  reaches the server or touches the lane, whose result `conclusion` needs; `docker/Dockerfile` on distroless static by digest; `compose.yaml`,
  the quickstart, with PostgreSQL over verified TLS and the hardening set;
  `trivy.yaml`, `.trivyignore.yaml` and `security/vex/`, the OpenVEX
  judgements a release is refused without.
- `SECURITY.md` and `docs/post-market.md`: the vulnerability reporting
  channels, the five-year support period of CRA Art 13(8) and the steps
  this repository follows for a fixed vulnerability.
- `.github/`: the issue templates, the pull request template, Dependabot
  (`github-actions`, `cargo` and `docker`), `actionlint.yaml`, `zizmor.yml`,
  the `setup-rust` action, the release workflows above and five others. `ci.yml` runs the workflow, shell
  and guard tier (the `lint`, `guards` and `changelog-guard` jobs) and the
  Rust tier (`detect`, `rustfmt`, `clippy`, `nextest`, `e2e`, `rustdoc`,
  `cargo-deny`), and its `conclusion` job is the single required check on
  `main`; `pr-guards.yml` re-runs the changelog guard when its escape label
  changes; `codeql.yml` analyses the `actions` and `rust` languages;
  `sonar.yml` runs the SonarQube Cloud analysis with the coverage of an
  instrumented run; `scorecard.yml` runs OpenSSF Scorecard; and
  `e2e-ehrbase.yml` runs the container suites against EHRbase, an
  informational lane outside `conclusion` (`.claude/rules/ci-cd.md`).
- `.claude/`: the working discipline (below).

## Issue workflow (the loop)

The tracker is GitHub Issues; the open issue list is the worklist
(`.claude/rules/issue-workflow.md`). Type, priority and effort are GitHub's
native issue type and the organisation's `Priority` and `Effort` fields, set
with `scripts/gh/fields.sh`; every issue is filed with `scripts/gh/fields.sh
new`. A Task carries exactly one work-kind label, and domain labels
(`spec:PROC`, `spec:CDS`, `spec:openEHR`, `research`) are added as needed.
Read an issue with `gh issue view <n> --json title,body,comments`, never
`--comments`. Milestones are releases, stepping by 0.0.x. Native sub-issue
and dependency edges are set only with `scripts/gh/rel.sh`
(`.claude/rules/issue-relationships.md`). There is no roadmap board
(`.claude/rules/project-board.md`). A PR declares `Closes #N`, one keyword
per issue, and is armed with `gh pr merge <n> --auto`. New work found en
route is filed and fixed before the next unit starts.

## Model orchestration (workflows and subagents)

**When the session runs on Fable 5 (effort `high`), Fable is the orchestrator,
not the implementer.** Fable plans, coordinates, reviews, and does the taste-
and intelligence-heavy work itself; it fans implementation out to subagents
via the `Agent` tool (`model: 'opus'`, the newest Opus; the
`.claude/agents/*` definitions with `model: opus` pick it up), never a
`Workflow`, whose agents cannot be messaged (owner 2026-11-01). Every
subagent runs on Opus, research and review included; never pass `fable` to
`Agent` (owner 2026-10-30). The main loop does not auto-delegate, so this
section is the standing instruction that it should.

| model     | cost | intelligence | taste |
|-----------|------|--------------|-------|
| fable-5   | 2    | 9            | 9     |
| opus-5    | 4    | 8            | 8     |

Only these two models are used. Sonnet and Haiku are not used in this
project; never pass them to `Agent` or `Workflow`.

- **Orchestrator (Fable 5, high):** owns the issue loop, the architecture
  research and its decisions, spec-conformance judgement, and the hard
  bespoke logic (the task lifecycle, the execution and evaluation
  semantics of the PROC 2.0.0 and CDS 3.0.0 drafts, the commit of results
  to the CDR).
- **Delegate to Opus 5 subagents:** bulk implementation on a clear spec,
  file-heavy investigation and codebase analysis. Up to 10 implementation
  workers at once across the family (owner cap since 2026-11-03). Prefer one
  worker with the full spec over splitting a coherent task. Tell workers not
  to spawn their own subagents, to write scratch files only under their own
  scratchpad subfolder, and never to wait with a self-matching `pgrep -f`.
- **Reviews:** spec questions go to `spec-researcher`; bounded
  implementation to `implementer`. Both are handed the governing spec
  sections in the prompt.

Discipline is unchanged for subagents: they obey the hard rules below.

## IMPORTANT hard rules

- **Family rules carried in `.claude/memory/` (index `MEMORY.md`).** A removal
  aid lives exactly one release and the next release deletes it fully; no
  legacy support is ever kept (owner hard rule 2026-11-09,
  `no-compat-shims.md`). Build the proper solution even when it breaks an API
  and moves the minor version (owner 2026-11-08, `no-half-solutions.md`). A
  production value map goes only through the terminology server, never an
  embedded copy (owner 2026-11-09, `terminology-via-server.md`). Where the
  EHDS Regulation conflicts with an openEHR or other standard's text, the
  Regulation wins (owner 2026-11-09, `ehds-above-openehr.md`). A family-wide
  rule lands in every family repository, this one included
  (`family-memories-every-repo.md`).
- **The specification text is the oracle**: FerroHEALTH's PROC 2.0.0 and
  CDS 3.0.0 drafts (`docs/drafts/`), the openEHR Expression Language,
  ITS-REST and AQL, and the openEHR reference and archetype models.
  Read the governing section before implementing or reviewing, and cite it
  in every `// NOTE:`; never resolve a question from memory or from another
  implementation. Where none governs a decision, say so: "no specification
  governs this: our own design" (`.claude/rules/spec-adherence.md`).
- **No clinical data leaks**: no clinical value, identifier, token or
  password in a log line, a `Debug` rendering or an error message. No
  patient data in a fixture, ever.
- **Never send the user's email address to any service**, a `User-Agent`
  header included.
- **Never hand-edit a `// @generated` file**, here or in a dependency.
- **Comments follow RFC 505 and RFC 1574 with hard budgets**: line comments
  only, `// TODO(#NNNN):` naming its issue, `// NOTE:` as a citation and one
  sentence (`.claude/rules/comments.md`, enforced by
  `scripts/checks/comment-style.sh`).
- **Prose follows `.claude/rules/writing-style.md`**: no em dashes, no "not
  X but Y", no decorative triads, no filler buzzwords
  (`scripts/checks/writing-style.sh` catches the mechanical half).
- **Branches use conventional types** (`feat/`, `fix/`, `chore/`, `docs/`,
  `refactor/`, `perf/`, `test/`, `ci/`, `build/`, `release/`) as
  `<type>/<kebab-case-slug>`, in a worktree under `.claude/worktrees/`. Every
  commit is signed; `main` takes changes only through squash-merged pull
  requests. Never force-push `main`, never merge with `--admin`.
- **NEVER add AI or Claude attribution** to a commit, PR, issue, comment, or
  code comment: no `Co-Authored-By`, no "Generated with", no emoji footer,
  ever. A `PreToolUse` hook blocks a commit or PR command carrying one.
- **Keep the changelog.** `CHANGELOG.md` follows Keep a Changelog 1.1.0:
  every change with user-visible effect adds one fragment,
  `changelog.d/<issue>-<kebab-slug>.<section>.md`, in the same PR and never
  edits `[Unreleased]`; the release cut assembles the fragments
  (`changelog.d/README.md`, `.claude/rules/changelog.md`,
  `scripts/checks/changelog-guard.sh`).
- **The README says what is built and what is planned.** Until the book
  exists, a change that builds a planned item updates the README in the
  same PR, and nothing unbuilt is described as existing.
- **Never weaken, skip, or delete a test** to make a build pass
  (`.claude/rules/testing.md`).
- **Record progress on the tracker and commit before ending a session.**
- **Remove a worktree once its PR merges.**
- **Every agent follows `.claude/rules/worker-discipline.md`**, the standing
  worker rules built from what the other products ran into: signed local
  merges and no force push or rebase of a pushed branch, bounded wait loops,
  processes stopped by PID, the podman lock, no budget raised, no test that
  depends on timing, one accepted form for every machine-read name. The
  `worker_discipline` and `protect_generated` hooks and the guards it names
  hold what a tool can; `.claude/memory/lessons-from-the-family.md` lists
  each lesson with its source.

## Licence

The project's own code and text are under the **Business Source License 1.1**
(`LICENSE`, `NOTICE`), Licensor Cadasto B.V. (info@cadasto.com), Change
License Apache 2.0 four years after each version. Cadasto B.V. handles the
business side, the commercial licence included; the maintainer handles the
technical side. Every first-party file carries
`SPDX-FileCopyrightText: Cadasto B.V.` and `SPDX-License-Identifier: BUSL-1.1`
in its header, held by `scripts/checks/versions.sh`. A contribution is
licensed under the same terms (CONTRIBUTING.md § Licensing of
contributions), accepted by opening the pull request. Vendored
specifications keep their upstream terms, recorded in a `PROVENANCE.md`
beside each tree (`.claude/memory/license-busl.md`).

## Working discipline (`.claude/`)

- Rules: `writing-style` (copied verbatim from the family), `comments`,
  `reliability`, `rust-style`, `testing` (standing for the first Rust
  file), `spec-adherence`, `vendored-inputs`, `changelog`,
  `issue-workflow`, `issue-relationships`, `project-board`, `ci-cd`,
  `worker-discipline`. The
  rules for code generation, crate publishing, the book and the viewer join
  with their lanes.
- Agents: `spec-researcher`, `implementer` (both on Opus 5).
- Skills: `/spec-lookup`, `/next-task`, `/phase-done`, `/phase-status`.
- Hooks: `no_attribution_guard.sh`, `block_dangerous.sh` (with
  `--self-test`), `worker_discipline.sh` and `protect_generated.sh` (each
  with `--self-test`, the tokenizer they share in `hooks/lib/`),
  `conflict_markers_guard.sh`, `docs_style.sh` (the
  writing-style guard over an edited page of the published prose),
  `session_start_issues.sh`, and `rust_fmt_clippy.sh` (rustfmt and the
  comment-style guard over an edited `.rs` file, shellcheck over an edited
  `.sh` file).
- Memory: `.claude/memory/MEMORY.md` is the index; every learning is a
  tracked file there.

## Sibling projects

All under FerroHEALTH, read-only prior art from here: read their code, rules
and history freely, and change them only in their own checkout, branch and
pull request under their own `CLAUDE.md`
(`.claude/memory/sibling-projects.md`).

- **FerroEHR** (`../FerroEHR`): the openEHR CDR, the reference CDR FerroTASK
  will read from and commit to over ITS-REST, never a compile-time
  dependency; it publishes the `openehr-*` crates.
- **FerroBRIDGE** (`../FerroBRIDGE`), **FerroFED** (`../FerroFED`),
  **FerroPIX** (`../FerroPIX`) and **FerroTERM** (`../FerroTERM`): the other
  products. FerroPIX and FerroBRIDGE are the models for this repository's
  setup.
- **FerroSMART** (`../FerroSMART`): the SMART App Launch 2.x authorization
  server and the `ferrohealth-smart`, `-authz` and `-session` crates.
- **FerroSYS**, **FerroAUDIT** and **FerroUI** (`../FerroUI`): the shared
  crates for system plumbing, audit, and the server-drawn console
  components the viewer will use.
- **FerroHEALTH** (`../FerroHEALTH`): the family site and book.

## References

- FerroHEALTH's Task Planning 2.0.0 draft: `docs/drafts/proc/openehr_proc.adoc`
- FerroHEALTH's CDS 3.0.0 draft: `docs/drafts/cds/openehr_cds.adoc`
- openEHR Expression Language:
  <https://specifications.openehr.org/releases/LANG/development>
- openEHR ITS-REST 1.1.0:
  <https://specifications.openehr.org/releases/ITS-REST/Release-1.1.0/>
- The tracker: `gh issue list --state open`.
