<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Entries wait as fragments under `changelog.d/` until a release assembles them.

## [Unreleased]

## [0.0.3] - 2026-12-10

### Added

- Erasure reconciliation against the CDR's existence check: `ferrotask erasure reconcile`, as the privacy role, unwraps every subject key under the key-encryption key (each unwrap recorded in the key's history), asks the reference CDR's `GET extensions/v1/admin/ehr-existence` 100 EHR ids a call under its own client credentials (`[credentials.privacy_cdr]`, a `private_key_jwt` grant asking only for `__ferroehr.ehr_existence`), raises an erasure candidate for a `deleted` or `unknown` answer and never for `exists` or a `404`, raises a dismissed candidate again only after a change of status, and lists every undecided candidate with its status, the CDR's deletion time and audit reference, when the check ran, whether a feed erase event was received and its linked instances, naming no EHR id. A CDR without the check raises nothing, and a failed check raises nothing and exits 1. `ferrotask erasure confirm <candidate> --cdr-reference <ref> --by <id>` queues the erasure and `ferrotask erasure dismiss <candidate> --reason <text> --by <id>` erases nothing; each is journalled under the privacy journal key and recorded in the key's history (#395).
- The privacy role's erasure steps reach the signed control-plane journal: each privacy-role erasure request, each confirmation and dismissal of a candidate and the completion of `erasure replay` commits its entry under the privacy journal key in its own transaction, naming only the subject's random key id and no EHR id or HMAC of one. `erasure run` reads the sink first and refuses while it cannot be read, journals the request with the erasure, and publishes before it exits. In safe mode the privacy role's erasure steps are taken once the journal replay is complete (#396).
- Decision records in the history: each record is one history row in a chain of its own under the record's id, so an evaluation with no plan instance is chained too, and its body is the record's canonical JSON sealed under the subject's EHR key, so its EHR id, composition version uids and value snapshots open only while that key exists and an erasure shreds them. The store treats the body as opaque, so a new record shape needs no schema change (#50).
- The journal check at every start and scheduler tick reads the newest head checkpoint the sink holds and finds a restore when the store lacks one of its chain heads, holds one with another chain hash, or holds no checkpoint with its root; safe mode is not lifted while such a head is missing, and a checkpoint a restore epoch supersedes is no longer compared (#508).

### Removed

- The GDL2 2.0.1 reader, compiler and evaluator, the `ferrotask-gdl2` crate
  and the `--kind` option of `ferrotask artefact check`. FerroHEALTH's Task
  Planning 2.0.0 and CDS 3.0.0 drafts replace PROC Release-1.7.0 and GDL2
  2.0.1, and until their readers land `artefact check` reads the OPT files
  and the settings it is given and refuses every artefact (#471).

## [0.0.2] - 2026-12-10

### Added

- Pseudonymised subjects: every identifier that resolves to the subject is sealed with AES-256-GCM under its EHR's own 256-bit key, bound to its key id and column, and each key is stored wrapped under the key-encryption key (`[keys.kek]`, through `ferrohealth-secret`, never in the store), its row found by an HMAC-SHA-256 of the EHR id under every retained lookup key (`[[keys.lookup]]`); a key shorter than 256 bits is refused, and key material is zeroed once used. `ferrotask erasure run --ehr <id>` and `--pending`, as the privacy role, erase by crypto-shredding: they decrypt nothing, abandon the running instances, delete the operational rows of every instance of the EHR, destroy its key and record only the key's id, every chain still verifying; a run that finds no key reports `no_subject_key` and exits 1. Erasure rows name the EHR's random key id. `ferrotask keys rotate-lookup --to <id>` re-indexes every key under a new lookup key (#141).
- `ferrotask anchor sign`, the signer role's scheduled job: a signed anchor per instance over its oldest rows past retention, so the retention role can delete them, and a head checkpoint over every active chain head with its RFC 6962 Merkle root chained to the previous checkpoint, both signed with the ML-DSA-65+Ed25519 anchor key (`keys.anchor_file`), each checkpoint published to the sink and marked published once. `ferrotask verify` checks every chain from its signed anchor, every checkpoint against its leaves and every published head against the store, so a chain cut short from its newest end is found, and exits 1 when anything does not verify. `ferrotask keys anchor-key` makes an anchor key; a classical anchor key or certificate (`keys.anchor_certificate_files`) stops `config check` and the start (#155).
- Per-artefact and global halt switches for a recall: a clinical approver or an administrator sets and releases each through the halt service, each step committed with its signed journal entry and taking effect at once on every replica with no redeploy. Every GDL2 evaluation of a halted artefact, and every evaluation under the global halt, is refused before it reads anything. Safe mode holds the global halt, a halt is taken during a sink outage and in safe mode while a release is not, a journal replay re-applies every halt and release, and safe mode is lifted through the halt service once its replay is complete (#157).
- Every control-plane change reaches the out-of-store sink: each entry type is accepted only under its role's journal key, the publisher appends the committed outbox rows in sequence order, marks a row the sink already holds and stops at a fork, and the check at start and on every pass enters safe mode on a new cluster, a new timeline or a store behind the sink. While the sink cannot be written only a halt or a safe mode entry is taken. `ferrotask journal resolve-fork` resolves a fork under the signer journal key with the sink authoritative, superseding the store's forked rows in a published fork record. The replay of a safe mode's window verifies every entry's ML-DSA-65+Ed25519 signature under its role's key and records each refusal, and safe mode lifts only once the window is replayed. A segment anchor opens a sink segment and a state checkpoint restates every control-plane row in force, so the chain verifies from the oldest remaining segment. `serve` and `migrate` need `keys.journal_file` and `[journal.sink]`, and `migrate` publishes its own rows before it exits; the `journal` runtime setting gains `segment_interval_months` (#174).
- Deploying an approved artefact: the store reads whether an artefact may be deployed (uploaded, approved for exactly the OPT hashes it names, not retired, and halted neither globally nor itself) and writes each `deployment` version with its signed control-plane journal entry in one transaction. The server's deployer runs every deployment step against the CDR through the CDR port before it writes, so a failed step leaves no current deployment and reports the step with the CDR status and request id and never the CDR's error body, and it reads the readiness again under the deployment lock before the write (#402).
- `serve` runs a scheduler loop on every replica. Each tick rereads the
  runtime settings, runs the journal check, and fires the timers due by the
  database clock, each exactly once across replicas. No timer fires in safe
  mode, and a halt holds the timers of its artefact. On shutdown the loop
  finishes the firing in hand within `server.shutdown_timeout` and claims
  nothing more (#477).
- The execution store keeps the execution scopes of section 7.5. Leaving a
  scope leaves every scope inside it and disarms its timers and
  subscriptions in the same transaction, and nothing is armed in a left
  scope. Durable timers take effect exactly once across replicas and
  restarts: they are claimed by the database clock with
  `FOR UPDATE SKIP LOCKED` and fired in the claim's transaction. Clock
  times keep the zone they were armed in, customary times resolve through
  the deployment's table, and a deployment without a global work plan
  timeout is refused (#60).
- `ferrotask retention run` purges the history under the retention role's own credential (`store.retention_url_file`). Each run reads the periods from the `retention` runtime setting, so a period changed at run time applies to the next run without a restart. The purge removes only the oldest segments a signed anchor covers, and the chain still verifies from that anchor (#65).
- A history row's retention period is the longest of every `retention` entry whose table group (`history`, `decision_record`), artefact kind and data category match the row, or the default of three years. The settings validation refuses an entry that names no scope, names one twice, or falls below the floor or the backup horizon (#65).

### Changed

- FerroTASK takes `ferrohealth-server` 0.16.5, whose `run::Run` installs the
  family TLS provider as the rustls process default, with
  `ferrohealth-telemetry` 0.6.4 and `ferrohealth-usage-report` 0.9.1. The
  binary's own install of that provider is gone, and its clients still fall
  back to X25519 with a peer that lacks X25519MLKEM768 (#452).

### Removed

- The untyped `scope` of a `retention` period and the history's `retain_until` column are removed. A row's expiry is computed from the `retention` setting each time the purge runs (#65).

### Fixed

- A durable timer whose effect fails is free for the next loop as soon as the firing returns: the claim is rolled back at once, where it stayed locked until its database connection was used again (#494).
- A timer that fires while another transaction leaves the scope it is armed
  in no longer deadlocks with that leave: the leave locks the scope row so
  that the timer's foreign key check passes, and waits for the firing to
  commit (#60).

## [0.0.1] - 2026-12-10

### Added

- A Task Planning `SYSTEM_CALL` takes its signature from the system it names: each operation in the `systems` runtime setting lists its parameters, each typed by an `EL_TYPE_DEF` descendant class name and required unless marked `optional`, and the engine refuses a call whose bound or mapped parameters name an unknown parameter, supply one twice, bind one at another type or leave a required one out. `EL_TYPE_DEF` is the one type-definition class read; `EXPR_TYPE_DEF` is refused in a definition and in a signature, and a configured system may not take a built-in system name (#119).
- Quantities in different units compare by UCUM through `ferrobridge-fhirpath`'s `ucum` module: `1 g` is more than `500 mg`, and units that do not convert (not commensurable, no UCUM expression, an arbitrary or unsupported special unit, another units system, a magnitude outside the decimal range) compare as unknown, never as an error or false (#129).
- The published-head sink of `docs/architecture.md` section 8.5, configured under `[journal.sink]`: a directory on a file system that enforces append-only (`kind = "file"`), one file per segment with one synced write per record and a torn final line skipped, or an S3 bucket with object lock in compliance mode (`kind = "object_lock"`), one object per record written once with its segment's retain-until date, signed with AWS Signature Version 4 and reached over TLS 1.3 with the server verified. It holds journal entries, signed aggregate heads and the record that opens each segment, and deletes nothing (#155).
- The engine's clock port, the one source of time an evaluation reads, and the testkit's clock sidecars: each GDL2 corpus case runs at the instant and IANA zone its sidecar names, or at the fixed default `2020-01-01T00:00:00Z` in UTC, never at the wall clock (#175).
- `ferrotask serve` sends the FerroPULSE installation report through `ferrohealth-usage-report`: a start report and a daily report carrying the instance id, version, licence, deployment, uptime, host size, the profile, the store's and the settings' readiness and coarse latency per route group, and no clinical content, EHR id, URL or request path. `[usage_report] enabled = false` and a CI run stop it, and the quickstart keeps its instance id on a `ferrotask-state` volume (#181).
- The decision record as an engine value: the artefact, engine version and instant, each input by EHR id, composition version uid, path and an HMAC-SHA-256 digest that names its key, the terminology mapping versions, each rule's outcome and reason, the outputs, the automation class with its grant, the acting party, and the terminology notes by id and never by value. `[decision_record]` names the digest keys, a retired key verifying and never digesting, and turns value snapshots on, which the server reports at start and as a degraded `value_snapshots` readiness indicator (#223).
- The Cargo workspace with the FerroHEALTH lint set, the release profile that keeps overflow checks and unwinding panics, the pinned toolchain, `cargo deny`, and the empty `ferrotask-engine` crate (#27).
- The README badges: the version of each standard FerroTASK implements, the
  SonarQube Cloud quality gate and coverage, the open errata, the
  specification patches, and the EHDS and CRA design records.
  `scripts/checks/conformance.sh` draws them from the pins, the patches and
  the pass lists, adds the corpus, perf and release badges once each has a
  source, and CI fails a badge that disagrees with its source (#274).
- Every operational setting is a runtime setting in the store: the `setting` table, a typed and versioned schema for the eleven groups with their safe defaults, validation that names every failing field path, the rights per class with a second person for every widening change, each step committed with its signed journal entry, reloaded on every replica without a restart, seeded and migrated by `ferrotask migrate`, and named in `/health/info`. `ferrotask keys journal-key` makes the journal key the seed is signed with (#277).
- The post-quantum inventory: `docs/post-quantum.md` and
  `conformance/post-quantum.tsv` list every cryptographic use with its
  algorithm, whether it resists a quantum attacker, the standard of its
  post-quantum form and the test behind each safe row, and the README
  carries its badge, held by CI. The testkit's PostgreSQL and
  `compose.yaml` offer the hybrid key exchange X25519MLKEM768 first
  (`ssl_groups`), a test shows the store connection agreeing on it, and
  `deny.toml` bans OpenSSL and `native-tls` (#279).
- The execution store `ferrotask-store` on PostgreSQL 19: forward-only migrations applied under an advisory lock, the tables of the store, the application, signer, retention and privacy database roles with their grants and the row-level policy that limits history deletion to anchored, expired segments, and every connection refused unless it runs over TLS 1.3 with the server verified (#35).
- The `ferrotask` binary: `serve` answers the health routes under the family's stack and drains on `SIGTERM`, `config check` reports every key and refuses an unknown one with its path, `healthcheck` probes readiness, and `migrate` applies the store's migrations under the schema owner's credential while `serve` runs as the application role (#36).
- Every input digest of the decision record names its algorithm, `hmac-sha-256`, beside its key id, in the value and in its serialised form, and a digest that names another algorithm or none is refused when it is read for verification (#367).
- The release lane: a `v*` tag cuts a release from its changelog section once
  its milestone is empty, with static musl and glibc binaries for `x86_64`
  and `aarch64`, a CycloneDX and an SPDX SBOM per target, SLSA Build Level 3
  attestations from reusable workflows, the `ghcr.io/ferrohealth/ferrotask`
  image on distroless static for `linux/amd64` and `linux/arm64`, and a
  vulnerability record that refuses a finding without an OpenVEX judgement
  under `security/vex/`. Each release attaches `compose.yaml`, a quickstart
  that runs the image beside PostgreSQL 19 over TLS 1.3 with the server
  verified (`docs/release.md`) (#39).
- `SECURITY.md` states the family's vulnerability procedure, its two
  reporting channels (GitHub private vulnerability reporting and
  `security@cadasto.com`) and the support period: security fixes for at least
  five years after each release, shipped in the newest release only
  (Regulation (EU) 2024/2847 Art 13(8) and 13(10)). `docs/post-market.md`
  holds the steps this repository follows, and `scripts/release/plan.sh notes`
  writes each release's notes with the month its support period ends
  (Art 13(19)) (#40).
- The GDL2 reader, `ferrotask-gdl2`: a guideline in the published GDL2 JSON form reads onto `openehr-cds`'s generated model and writes back, with every member the patched model does not define, every `id` unequal to the key that holds it and every repeated member refused with its JSON pointer, and every expression read by FerroTASK's own GDL2 expression grammar into the model's expression classes, the attribute suffix, the predicate path, `null`, `fired()`, `∀`, `use_template`, unary minus, `e`, real, date and negative ordinal constants included (#44).
- The GDL2 compiler of the engine: a guideline the reader read onto `openehr-cds` compiles once at load into an immutable program keyed by the SHA-256 of its canonical bytes and of every OPT its bindings resolve against, fetched through the definition port. Every binding path resolves against its OPT to the data value types it admits, every variable to a binding or a local variable, every expression is typed, every gt-code is checked against the terminology, and every refusal is reported at once with its JSON path, among them a binding with no `template_id`, `ThenAssignsInput`, `WhenReadsUnassigned`, a `fired()` that names no rule, `∀` over two bindings and an upload over 1 MiB. An `INPUT` binding's `is_a` predicate stays out of its read plan, which selects the tested element. A recheck refuses a program whose OPT the CDR now serves with another hash (#46).
- The terminology port behind GDL2 `is_a`: the versioned `[terminology]` mapping from openEHR terminology ids to FHIR system URIs with the shipped defaults and their aliases, every reached binding classified at load (a code to `CodeSystem/$subsumes`, an implicit value set or a value set canonical to `ValueSet/$validate-code`, a canonical checked with `ValueSet/$expand` and `count` 0), unknown for a value in another terminology or under an unmapped id, a typed failure carrying the server's status and body for a failed call, and the adapter over `ferrobridge-term`, with `ConceptMap/$translate` behind `[terminology] translate`, off by default (#47).
- The GDL2 evaluator of the engine: one compiled guideline runs for one subject at one instant through a data port, reading each `INPUT` binding in composition version uid order, testing its `is_a` predicates per entry and applying its `max` or `min`, gating on the pre-conditions, running the default actions and then each rule once by priority, ties by gt-code. Assertions follow Kleene's three-valued logic, an absent or unknown value makes every operator but `== null` unknown, `count` and `sum` over no entries give 0 while `max` and `min` give absent, an uncoded or absent element reads unknown in a condition with no terminology call, a repeated element outside an aggregate is ambiguous, quantities compare by UCUM, the transcendental functions run on the pure-Rust `libm`, `round` takes ties toward positive infinity and fails on NaN, infinity or overflow, and `.precision` rounds an output as it leaves. An output whose value is unknown is named in the decision record and never handed on as a value, and every evaluation returns its decision record (#48).
- Guideline sets in the engine: the members of a set run in the topological order of their output-to-input edges (an `OUTPUT` element feeding an `INPUT` element of the same archetype and path), ties broken by guideline id, and a set with a cycle is refused with the cycle's members named. A member whose pre-conditions fail produces no output and the set moves on. An earlier member's outputs pass in memory to the bindings they feed, an unknown output passes as unknown, and nothing is committed to be read back; a guideline evaluated outside a set never sees another's outputs (#49).
- Task Planning conditions compile and evaluate through `openehr-lang` 0.10.0: each expression is parsed into its EL tree, type-checked against the plan's context values (BASE foundation types and RM `DATA_VALUE` types, `$var_name` and `$varName` naming one variable) and evaluated over their values, with an absent value leaving the condition unknown; a condition that does not parse or type-check refuses its artefact with the located error, and every free variable is classified as patient-derived or workflow for the automation policy (#56).
- The automation policy's load classification in the engine: every output checked against the action class its upload manifest declares from the closed list of ten, its RM class and its trigger, so a deny-listed class, an `INSTRUCTION` or `ACTION`, or an unclassified output on an unattended path is refused with its path, a `worklist_priority` output needs a known target and one `DV_COUNT`, and an unattended discharge written as an `ADMIN_ENTRY` is refused by its class. Dispatches to an undeclared operation or endpoint are refused, an unattended call of any class but `logistics` or on a patient-data trigger is a proposal, a timeout never completes a task, non-human input never cancels one, and every engine move patient data can steer is a proposal. The approver's confirmed classes are checked again, and an A2b grant is enabled only by a clinical approver who is neither an author nor the uploader, with each field of the controller's basis, on the program key a changed artefact or OPT hash lapses (#63).
- The automation policy's run-time, commit and dispatch checks in the engine. An A2b action applies only when every bound input was read present and none unknown, a grant covers the action on the current artefact and OPT hashes, the deployment switch read in the action's own transaction is on, and the CDR declares that it binds a system caller; absent inputs withhold it and name the bindings in the decision record, and any other missing condition makes it a proposal. A stored worklist priority orders a list only while all five read-time conditions hold. The commit point re-checks every entry by its approved class and RM class and refuses a commit under another identity and any change to a human-authored entry. Each dispatch is checked against the current `systems` snapshot, holding the task on a missing operation or a changed class or signature. A GDL2 evaluation reports each input binding present, absent or unknown, and a proposal is confirmed only by a person and only for the effect it showed (#63).
- The store applies a task transition in one transaction: it reads the task row, takes the engine's decision, writes the new state with the row version compared and appends the history record. A concurrent transition on the same task is refused with a conflict, so each transition is applied once (#64).
- The history is a SHA-256 hash chain per plan instance over a fixed byte frame (`ferrotask_store::chain`), and each row names its hash algorithm. The chain check detects a removed or altered row and refuses an algorithm it does not accept. Task and plan rows carry TP's `TASK_EVENT_RECORD` and `TASK_PLAN_EVENT_RECORD` as canonical JSON, and each row names the artefact kind and data category its retention follows (#64).
- TP conditions read EL operators with the precedence of the grammar `openehr-lang` parses (openEHR-antlr4 `767ce213`), which the patched EL §5.2.2 states: `or` and `xor` on one left-associative level, equality below comparison, and one `not` over a terminal above every binary operator, so `a xor b or c` is `(a xor b) or c` and `not a = b` is `(not a) = b` (#122).
- New artefact versions, terminate-and-restart and retirement in the store: a plan instance keeps the artefact it was materialised from for its life, and the store refuses any change to it; a new instance is materialised only from an approved artefact; a terminate-and-restart abandons the running instance and materialises one for the same subject on a newer version of its Task Planning artefact, in one transaction; retiring an approved artefact appends its `retired` approval row with a signed journal entry, after which new instances and new evaluations from hooks and the API are refused, instances already running continue, and no A2b grant on the retired hash acts (#142).
- `ferrotask artefact check --kind gdl2 <file>`: reads a GDL2 guideline, validates it and compiles it with no CDR, against the OPT files given with `--template` (each keyed by the `template_id` it states) and under a settings document given with `--settings`, or the settings of the store the configuration names. It prints the load report (the program and template hashes, the terminology mapping version, the outputs and the renderings it can produce), or every refusal with its JSON path, and exits 1 when the artefact or the settings document is refused (#51).
- The CDR port of the engine and its ITS-REST 1.1.0 adapter, `ferrotask-cdr`, over the generated `openehr-its` client: resolve a subject to its EHR id, run an AQL query ad hoc or stored, read a composition at a version, fetch an ADL 1.4 or ADL2 operational template and commit a contribution. A `404` for the EHR reads as absent inputs; every other failure is a typed error with the operation, the status, the refusal class and the `X-Request-Id` FerroTASK sent, and never carries the CDR's error body. The base URL comes from the `cdr` runtime setting on every call, and the new `cdr` readiness indicator is degraded while none is set. The service identity's client credentials token comes through `ferrohealth-smart` and is renewed once on a `401`, and the client offers X25519MLKEM768 first. The testkit adds a fixture CDR that answers the port from files (#69).

### Changed

- The store judges its database URLs through `ferrohealth-config`'s strict transport rule, which accepts only `sslmode=verify-full` for every host, loopback and Unix sockets included; a refusal names the configuration key and the mode (#179).
- `[terminology]` and `[decision_record]` leave the bootstrap file for the `terminology` and `decision_record` runtime settings; the digest keys are `[[keys.digest]]` with `[keys] current_digest`, and an old file is refused with each unknown key's path. `ferrotask migrate` needs `[keys] journal_file`, and the quickstart makes it as a sixth secret (#277).
- Tests show the listener, the terminology client and the OTLP export
  agreeing on X25519MLKEM768 with a side that offers it and on X25519 with a
  classical-only one, against the family's test peer from
  `ferrohealth-server` 0.16.4, and the post-quantum inventory names each
  test. FerroTASK takes `ferrohealth-server` 0.16.4 and
  `ferrohealth-config` 0.5.3, which change nothing it does (#279).
- The execution store holds its anchors, head checkpoints, restore epochs
  and journal entries as OpenPGP v6 signature packets by the composite
  ML-DSA-65+Ed25519 (RFC 9980 algorithm ID 30) with the signing key's v6
  fingerprint, in place of 64-byte Ed25519 signatures, and every chain
  hash, Merkle root, HMAC index, sealed value and wrapped key names its
  algorithm. A row naming an algorithm the store does not admit is
  refused (#280).
- The GDL2 compiler and evaluator read the patched expression model of the new `openehr-cds`: a variable's attribute, checked against the bound element's RM type from the closed GDL table (`unit`, never `units`); a path operand, valid only in its own binding's predicates and resolved against the OPT; `null`, only under `==` and `!=`, true for an absent value, false for a present one and unknown for an unknown one; the two-level term bindings; unary minus over integers, reals and quantities; a date constant, compared with a date and with a date and time at date precision; and an output template's object, refused at load unless it is a JSON object. An empty quantity `sum` gives 0 in the unit its element declares (#321).
- The store's schema is now one migration file per purpose (roles, artefacts, runtime, history, erasure, journal, settings, grants), each creating its objects in their final form, in place of sixteen migrations that altered earlier tables. The catalog it creates is unchanged, but the applied migration versions and checksums differ, so a database made by an earlier build must be recreated: `serve` reports it not ready, and `ferrotask migrate` refuses it. Until v0.1.0 a schema change edits these files in place and a database is recreated, never upgraded (#401).
- The execution store runs on PostgreSQL 18 as well as 19, and refuses a
  server older than 18 at `ferrotask migrate` and at connect with an error
  that names the release it found. PostgreSQL 19 stays the default of the
  quickstart and the test suite; CI runs the container suites on both (#460).

### Fixed

- The store looks up an A2b grant by its artefact hash and the set of OPT hashes it was approved against, through one index over both (#178).
- The store follows the fifth design review: the application role may read the anchor tables and delete timers and subscriptions, every control-plane row names its journal entry, a priority row records whether it pins its item, and `commit_point` holds engine commits only (#178).
- The store follows the sixth and seventh design reviews: the OPTs an artefact compiled against and its compiled programs are stored by hash, an upload over 1 MiB is refused, approvals and A2b grants cover their OPT hashes, the journal head, safe mode and the current lookup key are stored, a subject key records its lookup-key version, and every control-plane row names its journal entry (#188).
- The store holds the control-plane journal as a transactional outbox: each change writes its signed entry into `journal_outbox` with the next sequence in its own transaction, only the publisher marks an entry published, `journal_head` records the cluster identity of the last commit, and a safe-mode entry records its replay window (#195).
- The quickstart `compose.yaml` makes its secret files readable by the
  containers' own users under Docker, inside a `0700` directory that keeps
  them private on the host, and its PostgreSQL init script refuses a missing,
  unreadable or empty password file where it created a role with no password (#205).
- A `$validate-code` answer of `result` `false` that carries an error issue,
  such as an unknown value set or code system, now fails the `is_a`
  evaluation with a typed error instead of reading as "not a member". The
  `terminology` setting refuses a code URI prefix that is empty, not an
  absolute URI, covers its system URI, is a value set form or overlaps
  another system's prefix (#309).
- A refused settings row and its journal entry name the refuser. The
  settings migration reads each group's current row again under the
  settings write lock, so a row approved after the plan is migrated in its
  turn and never overwritten. A journal append refuses a store whose
  cluster identity changed since the last control-plane commit, and the
  change enters safe mode with its signed entry. The signer and privacy
  roles read the journal outbox and set its published mark, and the store
  health reports a migration this build does not carry or one that
  changed (#313).
- A configuration or settings refusal carries its cause: the field a
  stored settings row fails on, the reason a digest key or the journal key
  is refused, and a journal key file that does not read, which is now read
  through the secret file reader and zeroed. Decision record digests
  compare in constant time and read only in lower-case hexadecimal, and a
  selection that names an entry outside its read is a typed error (#320).
- Every value an output is assigned and the compiler admits is committed, through one holding rule the compiler and the evaluator share. A quantity whose `precision` is -1 has no limit. A division by zero or another non-finite result is unknown with its cause, never a value. Every unknown output and unknown rule names its cause (the root binding, a non-finite result or an incomparable pair). Rendered values are escaped inside the template's JSON. Kleene `&&` and `||` record the same outcome in either operand order. The decision record names each entry an aggregate skipped for an absent element and each ambiguous read in a `then`. A guideline set's fed binding reads memory only and applies its read filter there, and a cycle error names only the cycle (#348).
- The store admits an A2b grant on each GDPR Art 22(2) ground with either Art 9(2) ground, (a) or (g), as section 10.2 records; it refused a contract ground with Art 9(2)(g) (#381).
- The terminology client and the object-lock sink fall back to X25519 again
  with a peer that lacks X25519MLKEM768. rustls 0.23.48 orders its default
  groups P-384 before X25519, so both clients had agreed on P-384. The binary
  now installs the `ferrohealth-server` provider as the rustls process
  default before it builds a client (#415).

