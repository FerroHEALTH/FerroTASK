<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Entries wait as fragments under `changelog.d/` until a release assembles them.

## [Unreleased]

## [0.0.4] - 2026-12-12

The PROC 2.0.0 and CDS 3.0.0 engine on FerroHEALTH's drafts. A deployed plan now runs: execution records in the history, timing and events, repeats and exits, the watch index over the CDR's change feed, restore and recovery, and the CDR identity and commit path that writes each commit point under its key.

### Added

- The engine allocates tasks as the PROC 2.0.0 draft defines it: `claim`, `release`, `assign` and `reassign` change only a task's owner, and the state only when `release` hands an underway or suspended task back to the worklist, each recording an `ALLOCATION_EVENT` in the history in the same transaction. Every refusal of the draft is a typed refusal, the engine assigns only by a deployment's rule, and two replicas racing to claim one task give one owner (#140).
- `serve` runs a commit lane under the service identity, whose token asks for the commit key query and the create scope of each waiting point's template. A failed engine commit waits a bounded exponential backoff with jitter, set by the new `cdr` runtime settings `commit_retry_initial_seconds`, `commit_retry_cap_seconds` and `commit_attempts`. Once its attempts run out the point moves to `commit pending`, is retried every cap or at once by an operator, and is never dropped. Every attempt is a sealed row of the point's own history chain with its outcome, CDR status, refusal class and request id (#143).
- After a restore, `serve`'s recovery lane asks the CDR once per safe mode for every FerroTASK commit key committed since the restore epoch's restore point, and records each work plan execution the store does not hold as lost, for `restore-anchor --lost-instances` to sign. `ferrotask restore-report` prints the restore report read before the lift: the epoch and the lost window, the journal replay and its refusals, the changes lost with the store, the erasure replay, the held commit points, the lost executions and the entries a fork record superseded. `docs/backup-and-restore.md` is the operator's procedure, with the fencing, positioned-feed and retention requirements (#144).
- A halt holds the commit points of the artefact it names, and the global halt holds every artefact's. The commit lane reconciles each such point by its key and writes nothing: a composition the CDR already holds is recorded as committed, and every other point moves to `held`. After the lift, and only then, a clinical approver or administrator releases a held point, which the lane commits after the same reconciliation, or discards it with a reason once the CDR answers that it holds no composition with the key. Each decision is a signed `commit_point_decision` journal entry and a record in the point's history. Lifting a halt commits nothing by itself (#161).
- Background reads go through `ServiceCdr`, the CDR adapter built only from
  the service identity's client credentials token: the change lane `serve`
  runs reads the feed and polls through it, so no background read can carry
  a person's exchanged token. The deployment guide states that the CDR must
  bind a system caller by every EHDS Art 8 restriction (#162).
- `ferrotask restore-anchor`, run by the signer role after every restore, signs and publishes a restore epoch: the restore point, the restored chain heads under their Merkle root, the newest published checkpoint the store still holds and the published heads it supersedes, chained to the newest published head. Run before the server it enters safe mode, and a safe mode entered on a restore lifts only once its epoch is written. `restore-anchor --lost-instances` signs the instances the recovery found lost, chained to the epoch. `ferrotask verify` accepts a fork from a published checkpoint only at an epoch whose ID 30 signature verifies, `anchor sign` refuses on a store behind its published heads, and a decision id of the lost window answers "record lost in restore at T" (#163).
- A2b runs only against a CDR that declares
  `ferroehr-restriction-binds-system` in its SMART discovery document. The
  server starts with A2b suspended, reads the declaration under the service
  identity at once and every `capability_interval_seconds`, and while it is
  unread or missing every A2b action becomes an A2a proposal and the
  `cdr_declaration` readiness indicator says why. Turning
  `unattended_clinical` on is refused against a CDR that answered without
  the declaration (#169).
- The service identity and the privacy role's CDR identity authenticate by
  `private_key_jwt` with an ML-DSA-65 key only: a classical key stops
  `config check` and the start, and no client secret is taken. With
  `client_certificate_file` and `client_key_file` the identity presents its
  certificate over mutual TLS to the token endpoint and the CDR and takes
  only certificate-bound tokens (RFC 8705). A CDR `401` with
  `insufficient_user_authentication` (RFC 9470) is the typed refusal
  `cdr_assurance_refused`: the change lane applies nothing, waits with a
  bounded backoff, and the health document's `cdr_assurance` indicator
  names the status and the request id (#170).
- In safe mode the change-feed reader moves no position: it scans for `erase` events, which wait as pending rows until the journal replay is complete and are then journalled, and after the lift it reads the lost window again from the restored position. After a safe mode FerroTASK reads the acknowledgement floor above the CDR's cursor and acknowledges nothing below it, so no acknowledgement answers `409`; a refused acknowledgement now fails the round. A `410` from the feed is reported in the health document as the degraded `cdr_feed_gap` indicator (#171).
- A definition whose `archetype_details` names a template is checked against that template's OPT2 through `openehr-adl`'s instance check (PROC 2.0.0 draft rule D7). Each finding refuses the definition with its JSON pointer, including a `DEFINITION_ID` that breaks a `C_STRING` pattern, and so does a template that is not loaded. The openEHR crates move to 0.12.1 (#375).
- FerroTASK loads ADL2 archetypes and templates of PROC 2.0.0 definitions through `openehr-adl`. Each one is validated against the openEHR RM extended by the draft's class table, each template is compiled to its OPT2, and every refusal names its artefact with the syntax errors or the validation codes and paths (#375).
- `ferrotask erasure replay`, run by the privacy role after a restore once the journal replay is complete: it queues again each erasure request and confirmation of the lost window, applies each candidate decision, drains the erasure queue so a subject erased in the lost window is erased again, and journals its completion under the privacy journal key, once per safe mode. An entry whose subject key the restored store does not hold is named, and `ferrotask restore-report` lists it, so the privacy role can make the request again by EHR id (#397).
- The CDS 3.0.0 decision module loader, `ferrotask-cds`: a module's JSON form reads onto the generated `openehr-cds` draft model in its one serialised form, and every load check of the draft's Conformance chapter runs, each failing check reported with its `L-` code and JSON pointer. It covers the module identifier and lifecycle, the RFC 8785 digest and the `openpgp` and `jws` signatures under the deployment's trusted keys, imports pinned by version and digest, the dependency manifest against the templates the CDR serves, the expressions typed through the EL check, the data requirements compiled through the engine's retrieve, output targets resolved in the operational templates, terminology, decision tables with overlap and completeness, rules, outputs, actions, cards and the automation rules. A deployment is checked again for its parameter values, ceiling and a deprecated module. The draft example's quantifiers now follow the EL grammar (`there_exists d : diagnoses ¦ …`) (#497).
- A loaded CDS 3.0.0 decision module evaluates for one subject at an
  injected instant and zone into its `EVALUATION_RESULT`: the requests
  admitted with their `R-` refusals, the data requirements read over the
  subject's compositions with their exclusions and input records, absent and
  unknown values kept apart under Kleene logic, the number, quantity and
  temporal rules of the draft, the terminology functions asked of the
  terminology server at the module's pinned versions, decision tables under
  each hit policy, rule sets under each policy, the outputs at their
  precision, and the emitted actions and cards. A module's own test suites
  run against it, and the draft's example passes its own (#498).
- The CDS 3.0.0 evaluation service (`evaluation`): `evaluate` refuses a
  request by the draft's request refusal codes before it reads any data,
  reads the subject's EHR through the caller's CDR port as the stored
  queries the module's deployment registered, evaluates the module with the
  terminology server answering through `ferrobridge-term`, and keeps the
  result as a sealed decision record. `get_result` returns a result only to
  a caller whose CDR reads the subject's EHR, and refuses an unknown `uid`
  and an unreadable one with the one code `R-RESULT-UNKNOWN`. A CDR that
  fails a query keeps a `failed` result with `cdr_failure` (#499).
- Exits and the interruption of underway work (PROC 2.0.0 draft,
  `EXIT_SPEC` and "Interruption of underway work"). An exit cancels the
  work nobody started in the exited item's scope, or abandons it for
  outcome `abandoned`. With `interrupting`, it holds a person's started
  task through a `HOLD` and cancels a callback wait at once with a
  cancellation to its target; without it, started work is left to
  finish. The exited group or task plan takes its outcome once no task of
  its scope is open, with a `STRUCTURE_EVENT` of kind `exited`, and an exit
  armed on a task plan ends the whole plan. The E9 conformance cases
  replace their pending line (#501).
- The engine records an engine move derived from patient data as a pending PROC 2.0.0 `PROPOSAL` that a performer or the deployment's confirming role confirms or rejects, and ends a person's started task only through a `HOLD` that its owner acknowledges, that expires at its `hold_until`, or that the performer's own end of the task releases. The store keeps both records with their history in one transaction, and a definition that sets `confirmation = none` on a patient-derived move is refused at load unless the deployment allows it (#502).
- The watch index of the Task Planning 2.0.0 draft's data requirements: an `on_change` external variable populated by a `QUERY_CALL` or a non-decision `SYSTEM_CALL` arms one watch per requirement, keyed by the EHR and archetype id, in the scope of the item that needs it, and leaving that scope disarms it. The change lane's sink finds the live watches of a changed composition's EHR on the archetypes its deployed template roots with one lookup and records each match once per contribution as a variable to read again; a change of an archetype no watch names records nothing. The refresh policy (`on_activation`, `on_use` with `max_read_age`, `on_change`) and the staleness of the newest entry read against a requirement's `currency` are decided by the engine (#503).
- Each work plan execution's history holds the PROC 2.0.0 draft's execution events, one per change of an execution record. Every task lifecycle move is recorded as its `TASK_TRANSITION_EVENT` through the transition table, and each event is numbered from 1 with no gap. An event that names an EHR or the subject is sealed under the subject's key, so an erasure shreds it. The history is held in `HISTORY_SEGMENT`s of at most 10,000 events, which close once and which the retention anchors follow, and `ferrotask verify` checks the segments and each event's number beside the chain (#505).
- `DECISION_CALL` of the PROC 2.0.0 draft. A definition is refused at load
  (rule D6) when a call's input or output map, its required inputs or its
  `result_variable` do not match the signature of the module it names, or
  when a library expression names no public definition of its type or a
  library with a required input no data requirement fills. A call is now
  evaluated once through the CDS evaluation service: its status finishes or
  fails the decision task, a failure with the coded reason the draft gives,
  its outputs set the mapped variables, and `result_variable` keeps the
  result's `uid`. The call records a `DECISION_EVENT` and one
  `CONTEXT_EVENT` per variable set. The TP cases cover D6 and E22 (#507).
- The EL expression check types what CDS master04 gives beyond EL's own
  operators: quantities and RM ordered values compared, quantities added and
  scaled, `DV_COUNT` and `DV_CODED_TEXT` converted where a number or a code is
  expected, `/` on two integers as `Real`, and every `DECISION_CONTEXT`
  function from the generated class table, on the `openehr-*` crates at
  0.12.0 (#524).
- A data requirement's element and anchor paths are checked at load against
  the deployment's operational templates: a path that names no node, can match
  more than one node within a row or ends at a type its `rm_type` does not
  admit is refused, an anchor path must end at a `DV_DATE_TIME` or `DV_DATE`,
  and an `OBSERVATION` requirement whose paths name more than one events node
  is refused, while one that names one gives a row per event (#525).
- The EL expression check of the CDS 3.0.0 and PROC 2.0.0 drafts in
  `ferrotask-engine`: an expression parsed and typed in the caller's scope,
  with the profile, name, shadow, temporal, quantity and interval refusals of
  CDS master04 and master05, each with its byte offset (#55).
- The loader of Task Planning 2.0.0 draft definitions, the new
  `ferrotask-tp` crate: a `WORK_PLAN` or `TASK_DEFINITION` read from
  canonical JSON onto `openehr-proc`, each unknown member refused with its
  JSON pointer, the definition rules D1 to D5 of the draft checked with each
  refusal naming its rule, and a loaded version immutable and keyed by its
  content hash (D8) (#55).
- The AQL poller compares the scope its CDR token was granted with the scope it asked for. Each watched template whose read scope the grant narrowed away is logged as a warning by name, and the `cdr_poll_scope` health indicator stays degraded, naming those templates, until a grant covers them again (#568).
- The executor creates, activates and terminates a PROC 2.0.0 work plan execution over the store, each phase one transaction with its history events, and refuses a halted definition at creation and activation. Parameter values are kept as `CONTEXT_VALUE` records, sealed for an individual subject. A performer's discretionary item addition is stored with its `STRUCTURE_EVENT` naming the performer, and the item's execution is created only when its group reaches it. The TP conformance cases now cover rules E1 and E2 (#57).
- The engine's `phase` module creates, activates and terminates a PROC 2.0.0 work plan execution. Creation refuses a halted or unusable definition, a subject of the wrong kind or EHR, and a parameter that is unknown, ill-typed or missing. Activation keeps the timeline origin set before it and creates one plan execution per top-level plan. Task and group executions exist only once execution reaches their item: the first member of a sequential group, every member of a parallel one, and the first iteration of a repeat (#57).
- `update_execution` changes a `planned` work plan execution's parameters, `based_on`, `encounter` and `timeline_origin` before activation. It records each parameter as a `CONTEXT_EVENT` of kind `set` and the other fields in one `EXECUTION_UPDATED_EVENT`. It refuses an execution that is already active, and activation keeps the origin set this way. An `ALLOCATION_EVENT` now names the `previous_owner` of a reassigned or released task. The TP conformance cases cover rules E3 and E28 (#57).
- `ferrotask artefact check --trust NAMESPACE=FILE` trusts an ML-DSA public key, read from a JSON Web Key of key type `AKP`, for the decision modules a namespace signs, so a published module's signature is checked offline; a key file that carries its private part is refused (#574).
- The CDS 3.0.0 draft carries the worked decision module `org.example::sepsis_screen.v1.2.0` that the Task Planning 2.0.0 draft's worked plan calls, published and signed with an example key, with its operational template and its test suite, so the two drafts' examples load together (#574).
- A CDS 3.0.0 module's test cases now judge their unattended acts: the
  outputs a case's ceiling and grant let the engine act on are decided by
  the draft's automation checks, without acting, and compared with the
  case's `expected_unattended`. The engine names each automation refusal by
  its `A-` code. A case's grant is bound to the module's digest with that
  grant removed, which the draft now states (#578).
- The engine holds the PROC 2.0.0 task lifecycle as one closed transition table: every move is checked against the draft's rows and the causes each row names, the engine's own moves keep the never-list, callbacks, retry and entered in error follow the draft, and every other move is a typed refusal (#58).
- FerroTASK's CDS 3.0.0 conformance cases under `conformance/cds-cases/`: an invalid module per load refusal code with the code and JSON pointer it is refused with, the deployment checks among them, valid modules whose own test cases cover each evaluation status and hit policy, and a refused request per request refusal code the engine decides, held by their pass list with the request service and automation rules marked pending, and the CDS cases badge in the README (#584).
- PROC 2.0.0 task groups in the engine: the aggregate state of sequential, parallel and choice groups, a choice by its conditions, value, first event or a performer, proposed when it reads patient data and the definition asks for confirmation, a performer's override under the group's override policy, and discretionary items added within their applicability, roles and count, each addition recorded with its actor. The store records a choice once, under the group scope's row version, and leaves the unchosen branches' scopes in the same transaction (#59).
- The engine dispatches PROC 2.0.0 draft hand-offs, external requests and
  system requests once through the deployment's dispatch channel, each with a
  new correlation id and its `DISPATCH_EVENT`: a blocking task is commenced and
  waits for its callback, a non-blocking one completes on dispatch, and a
  dispatch that cannot be made fails the task. A hand-off passes the work to its
  target plan, or starts its target definition as a work plan execution part of
  the task's execution. A `CALLBACK_NOTIFICATION` is matched to its open
  dispatch by correlation id alone and moves the task by the transition table,
  and a callback timeout or the end of the wait ends the task at once and sends
  its target a cancellation (#61).
- After a restore, `serve` recomputes the timers of every execution not
  ended from its state, once per safe mode, after it records the tasks the
  CDR shows done in the lost window. Each due instant is derived again from
  the execution's definition, its live scopes and the instant each record
  was reached, in place of the restored `timer` rows, so no timer of a
  scope left in the lost window is armed again. The timers fire only after
  the lift. `ferrotask restore-report` states how many executions it read
  and how many timers it armed (#619).
- The engine's `execution` module runs the PROC 2.0.0 operations `retry`, `cancel_execution`, `abandon_execution` and `replace_execution` on the execution records. Each returns the changed records and their history events: a retried task as a new planned execution naming the old, an ended execution with its tasks cancelled or held, and a replacement execution naming the execution it replaces (#62).
- The executor retries a terminal task execution as a new execution of its item beside the old one, and ends a running execution by `cancel_execution`, `abandon_execution` or `replace_execution` as the PROC 2.0.0 draft's "Ending an execution" gives. Every open scope is left and its timers and subscriptions are disarmed. A person's started task is offered back under a `HOLD`, and a replacement creates the new execution on the newer definition version, each history naming the other.
  The TP conformance cases now cover rules E5 and E16 (#62).
- The engine refuses a commit and a callback's entries for any EHR other
  than the one the task's entries belong to (PROC 2.0.0 draft, "Group
  subjects", `TASK_EXECUTION.Inv_entries_per_patient`): the execution's EHR
  for an individual subject, and in a group-subject execution the EHR of
  the task's patient focus or of its nearest focused enclosing item. Each
  entry is checked by reading its composition version in that EHR from the
  CDR, and a refused commit or callback stores nothing. The E10 conformance
  cases replace its pending line (#624).
- A reached item arms its timers in its own scope (PROC 2.0.0 draft,
  "Timing and events"). Each `DURATION_EVENT`, `TIMELINE_EVENT` and
  `CLOCK_EVENT` of its `start` and `exit`, and its `TIMEOUT_SPEC`, is due
  at the instant the draft gives in the execution's zone, and a timeout
  sets the item's `due_time`. A start timer that fires counts as its event
  occurring and makes the waiting task available once every condition
  holds. A timeout fails or abandons the open tasks of its item, holds a
  person's started task, ends a callback wait with a cancellation, or with
  `notify` leaves the item open and names who to notify. `RELATED_TIMING`
  sets `earliest_start` and `due_time` by the draft's table, across a
  daylight saving change, and a `before_*` relation whose point is not
  planned is checked when the point occurs, with `timing_violated`.
  Activation through the store arms the timers of what it reaches. The
  E12, E13, E18 and E25 conformance cases replace their pending lines (#627).
- A sequential repeat creates its next iteration only when the previous
  one ends (PROC 2.0.0 draft, `REPEAT_SPEC`, "Iterations"). The new
  iteration takes the next `execution_number` and `iteration`, and its
  start is gated at its `earliest_start`. With `period` the gate is the
  later of `plus(start, period)` and the end of the previous iteration.
  With `schedule` it is the first schedule instant at or after that end,
  and the first iteration also starts at a schedule instant. Each slot an
  overrunning iteration passed is recorded as `slot_skipped`. `max_count`,
  `until` and `until_condition` end the repeat; an unknown
  `until_condition` defers the next iteration. The E26 conformance cases
  replace their pending line (#628).
- The events an item waits for that are no timers (PROC 2.0.0 draft,
  "Events"). An `ITEM_EVENT` occurs when the most recent execution of its
  item in the same task plan execution enters one of its states while the
  waiting item is open, and occurs at arming when that execution already
  is in one. The `notify` operation makes every armed
  `NOTIFICATION_EVENT` of its kind occur whose `from` admits the poster.
  It is refused when no such event admits the poster, and a notification
  that arrives before its item is reached is recorded and satisfies no
  later wait. An `APPOINTMENT_EVENT` is armed again at the new instant
  when the scheduling system moves the appointment. The E20, E21 and E27
  conformance cases replace their pending lines (#629).
- An item execution is created with its focus (PROC 2.0.0 draft, "Group
  subjects", item "Patient focus"). The engine evaluates a task's `focus`
  over the plan context, and asks the CDR for the EHR of a `PARTY_REF` to
  a person, which becomes the execution's `ehr_id`. The execution's
  `ITEM_EXECUTION_CREATED_EVENT` carries both. A person whose EHR the CDR
  does not resolve fails the new execution with the coded reason
  `focus_unresolved`. Plan conditions read a context variable by its
  bare name, as the draft's expressions do. The E10 conformance cases now
  resolve their patients this way (#631).
- The engine reads an `EXTERNAL_VARIABLE` through its populating call: a
  `QUERY_CALL` runs its stored query at its version with `ehr_id` bound to
  the EHR the value is read against, a non-decision `SYSTEM_CALL` goes
  through the system caller port, and the output is stored as a
  `CONTEXT_VALUE` with its `CONTEXT_EVENT`, sealed for an individual and
  scoped to the focused item execution in a group. A refused or failed call
  stores nothing and reports the upstream status (#637).
- A watched external variable is read again when a matching change is
  pending or its newest entry passes its requirement's `currency`: the read
  goes through its populating call, stores the value with its
  `CONTEXT_EVENT`, settles the pending re-reads it answers and marks when
  the newest entry becomes stale, and only the armed conditions that read
  the variable are re-evaluated. A re-read that fails keeps its pending row
  for the next pass and stores nothing (#638).
- An artefact upload is stored with its signed journal entry, which carries the canonical bytes and each operational template's id, format and SHA-256. After a restore the journal replay asks the CDR for each template and applies the upload again only when every hash matches. Otherwise the upload is refused with the reason `changed_opt` and applied nowhere, and `ferrotask restore-report` lists each artefact so refused (#642).
- After a restore, the recovery lane records as completed every open task of
  a restored execution that the CDR shows committed in the lost window, with
  the composition version found, so no performer is offered work already
  done. The lane starts only with the key-encryption key (`keys.kek`), and
  its token also reads the templates the deployments watch (#644).
- After a restore, the change lane finds a CDR that serves its change feed only after its cursor, so the lost window cannot be read from the feed. It then rewinds the AQL poll position to the restore epoch's restore point, once per epoch, and polls beside the feed until the poll has passed the time of the restore. A deployment that polls with no feed rewinds the same way (#645).
- An informational end-to-end lane, `.github/workflows/e2e-ehrbase.yml`, runs the ITS-REST suites against EHRbase at its newest release (2.40.0) on pull requests and daily, outside the required checks. The testkit starts either CDR under `FERROTASK_E2E_CDR` (`ferroehr`, the default, or `ehrbase`), EHRbase on the preconfigured PostgreSQL its README names over verified TLS 1.3, both mirrored to GHCR by digest, and Dependabot moves the EHRbase pin to each new release. A test that meets an EHRbase deviation from ITS-REST 1.1.0 runs under an expected-failure marker naming its upstream report. The README's CDR compatibility section states that FerroTASK runs against EHRbase only once those deviations are resolved, lists each with its citation, says what works today, and records that EHRbase's documentation is silent on whether a system client is bound by EHR access restrictions (EHDS Art 8) (#649).
- FerroTASK's PROC 2.0.0 conformance cases under `conformance/tp-cases/`, one or
  more per definition rule of the draft, held by their pass list with each
  rule whose engine part has not landed marked pending, and the TP cases
  badge in the README (#66).
- A parallel repeat creates every instance when it is reached (PROC 2.0.0
  draft, `REPEAT_SPEC`). The instances come from `instances`, which is
  evaluated once as a count or a list, or from `max_count`. Each instance
  has its number as `iteration` and `execution_number`. A list element is
  bound to `instance_variable` as a `CONTEXT_VALUE` scoped to its
  instance. With `instance_is_focus` the element becomes the instance's
  focus, with its patient's EHR, or the instance fails with
  `focus_unresolved`. `join_count` completes the repeat once that many
  instances completed and closes the open ones. Activation through the
  store now creates the instances and resolves every focus through the
  CDR. The E14 conformance cases replace their pending line (#660).
- A parallel repeat reached with fewer instances than its `join_count`
  (none included) creates no instance (PROC 2.0.0 draft, `REPEAT_SPEC`).
  Its own execution, with no `iteration`, moves from `planned` to `failed`
  at once with the coded reason `join_unreachable`, whose text states the
  count. The draft's repeat section and transition table state this, and
  two E14 conformance cases cover no instance and one instance for a
  `join_count` of 2 (#668).
- A performer's `transition` of a task runs through the store in one
  transaction with its `TASK_TRANSITION_EVENT`, under the row version the
  caller read: the verb is checked against the PROC 2.0.0 lifecycle table,
  `start_early` against the item's `start.override`, `cancel` against
  `required`, `release` and `mark_in_error` against the caller's rights,
  and a move that ends a held task releases its hold (#690).
- A task that commits to an EHR can commit its performer's FLAT document
  inside the performer's own request: every entry carries the commit key of
  its task execution in `ENTRY.workflow_id`, the CDR is asked for the key
  before the write, and the move is recorded only after the CDR holds the
  composition. The committed entries are placed in the task's patient's EHR
  and recorded in `TASK_EXECUTION.entries` and
  `TASK_TRANSITION_EVENT.entries` (#690).
- A system task's output is written as a commit point under the commit key
  of its task execution, for the commit lane to commit under the service
  identity (#690).
- After a restore, `serve` replays the journal window of the lost window
  from the sink once the restore epoch is written. Each entry is verified
  against its role's journal certificate, and each artefact upload against
  the templates the CDR serves, so safe mode can be lifted. The three
  roles' certificates are one file named by the new bootstrap key `[keys]
  journal_certificates_file`, which `serve` needs. The start is refused
  when the file does not read, a certificate does not parse or names no
  one role, or a role is missing or named twice. `ferrotask keys
  journal-key` now takes `--role application|privacy|signer`, which its
  user ID names, and `ferrotask keys journal-certificates` writes the
  certificates of the keys on standard input (#695).
- The engine compiles each CDS 3.0.0 draft `DATA_REQUIREMENT` at load into one
  AQL query through `openehr-query`, bounded to one EHR and reading the latest
  version of each composition, refuses a requirement the CDS or PROC 2.0.0
  draft forbids with the JSON pointer of the refused member, and runs the
  retrieve's window, currency, selection, uncertain-row, order, reduction and
  cardinality steps on the rows a query returns (#70).
- A running PROC 2.0.0 execution moves on by itself after each reach and each end, as the draft's "Phases", "Availability" and "Aggregate state" define: a reached task with no start condition becomes available in the write that reaches it, each enclosing group takes its aggregate state (a completed join cancels its open members, holding a person's started task), a sequential group reaches its next member when the previous one ends, the task plan follows its body, and the execution terminates when its last top-level plan ends, all in the transaction of the move that causes them (#702).
- A fired timer now takes effect through the store, in the claim's
  transaction and once across replicas. A timeout fails or abandons its
  item's tasks that nobody started and holds a person's started ones. An
  exit ends its scope and settles once the underway work ends. A start or
  `earliest_start` timer reads the task's gate again and makes the task
  available once the gate opens. No timer fires in safe mode or under a
  halt (#703).
- Every task move runs one step after it, in the same transaction. The step
  lets the move's `ITEM_EVENT`s occur, creates a sequential repeat's next
  iteration at its gate when one ends (recording each slot the last
  iteration overran as `slot_skipped`), reads the relative timing of each
  waiting task again, and settles a waiting exit (#703).
- A record the engine creates on its own, such as a repeat's next
  iteration, names the service identity of `[credentials.service_cdr]` by
  its `client_id` as its actor. Without a configured service identity the
  scheduler applies no timer, and a step that would create such a record is
  refused (#703).
- A sequential repeat now stops by its `until_condition` and by an
  `until` that is an `ITEM_EVENT`. Before each further iteration the store
  evaluates the condition over the stored context values: `True` ends the
  repeat, `False` or a result driven by data that is not recorded lets the
  next iteration start, and an unknown result creates no further iteration.
  An `ITEM_EVENT` until that occurs while the repeat is open is recorded in
  the scope of its open iteration, and no iteration starts after that one
  ends (#705).
- A reach after a task move resolves what only the CDR resolves, as activation does: the next member of a sequential group or a sequential repeat's next iteration takes its focus and its patient's EHR, failing with `focus_unresolved` when the EHR does not resolve, and a parallel repeat reached as the next member creates its instances. The scheduler and a performer's transition reach through the CDR port of FerroTASK's service identity, inside the move's transaction. A sequential group whose next member is a parallel repeat not yet reached no longer reads it as ended (#706).
- Engine commits go to the CDR through commit points. A composition is built through the customer's template from a FLAT document with `openehr-sdt`, every entry carries the commit key in `ENTRY.workflow_id`, a decision module's output names the module in `guideline_id` or, on an `ADMIN_ENTRY`, in `feeder_audit`, and the composition is checked as an RM instance before it is sent, so a malformed one is refused with its path. The intent is stored, sealed under the EHR's key, before any CDR call, and every attempt first asks the CDR by a stored AQL query whether a composition with the key exists and adopts it, so a commit whose answer was lost is never written twice. A failed attempt keeps the CDR status, the refusal class and the request id, never the error body. A template that constrains `workflow_id` is refused as a commit template (#71).
- A sequential repeat whose `until_condition` is unknown when an iteration
  ends is recorded as deferred, and its repeated item stays open in its
  group. A re-read of a variable the condition reads evaluates it again:
  `True` ends the repeat, `False` or an absent-driven result starts the next
  iteration, and unknown keeps it deferred. The item's timeout ends the
  deferral, and an `until` that occurs while the next iteration waits at its
  gate keeps that iteration from starting (#718).
- A person's CDR calls carry that person's identity: `[credentials.onward]`
  configures the token exchange (RFC 8693) at the CDR's authorization
  server, which FerroTASK reaches as its service identity's client by
  `private_key_jwt` and asks for the `cdr` runtime setting's `scope_ceiling`
  read at each exchange. A token of another issuer, an unset ceiling and a
  refused exchange are typed refusals with the upstream status, and nothing
  falls back to the service identity. An engine commit's audit description
  names the decision record and the artefact hash, and for A2b the grant and
  its approver (#72).
- The AQL poller, the portable baseline of change detection: FerroTASK
  registers one stored query over `commit_audit/time_committed` and runs it
  from its own poll position, under a token for that query and the templates
  the deployments watch. It runs where no change feed reader is set, where the
  feed has no grant for the reader, and after the feed pruned events past
  FerroTASK's position, when it reads the lost window again (#73).
- Change detection through the reference CDR's change feed, an extension of
  that CDR: with `[credentials.service_cdr]` and the `cdr` runtime setting's
  `change_feed_reader`, `serve` reads both feed domains after FerroTASK's own
  position, applies each page with the position in one store transaction,
  acknowledges it, and turns an `erase` event into a journalled erasure
  request, held as a pending row during a sink outage. `config check` states
  what the CDR needs (#73).

### Changed

- The Task Planning 2.0.0 draft's `ALLOCATION_EVENT` records the owner before a change in `previous_owner`, present on a reassignment and on the release of an owned task, with invariants tying `owner` and `previous_owner` to the allocation kind. `PROC_DEFINITION.archetype_node_id` names the root node id of the archetype or template, `id1` in an archetype and its specialised form such as `id1.1` in a template, as ADL2's node identifier rules give it (#140).
- Deployment registers the AQL each data requirement of the artefact compiles to as a stored query on the CDR, under a name derived from the artefact's content hash and the requirement's path. A conflicting stored version or a refused registration leaves no deployment. The retrieve runs only that stored version, and FerroTASK no longer sends ad hoc AQL to the CDR (#314).
- `openehr-adl` and `openehr-am` join the workspace at 0.12.0, the ADL2 engine and AOM2 model the definition templates load through (#375).
- The decision record of every evaluation is the CDS 3.0.0 draft's `EVALUATION_RESULT`, kept as its canonical JSON and sealed whole under the subject's EHR key, both for a module evaluated through the API or a hook and for a Task Planning decision call. Each input record carries the draft's `sha-256` content digest of its entry. A Task Planning condition writes no result: its evaluation is recorded in the execution's history (#488).
- The store names a CDS 3.0.0 decision module's artefact kind `cds`, beside `tp` for a Task Planning definition, in the artefact table, the history and the `retention` runtime setting's `artefact_kind`. A retention period keyed `gdl2` is refused. The built-in system `gdl2.evaluate` is removed: a plan evaluates a decision module through a decision call (#493).
- The `openehr-*` crates move to 0.11.0, and `openehr-proc` and `openehr-cds`
  are taken with their `draft` feature, which carries the PROC 2.0.0 and
  CDS 3.0.0 draft models (#55).
- `ferrotask artefact check` loads CDS 3.0.0 decision modules through the CDS loader, with the OPT files it is given as the served templates, and prints each refusal with its load code and JSON pointer; a Task Planning definition's decision calls resolve against the modules loaded before it (#552).
- `ferrotask artefact check` loads PROC 2.0.0 work plans and task definitions through the Task Planning loader, in the order given into one set, and prints each refusal with its definition rule and JSON pointer; it exits 0 when every file loads (#552).
- The object-lock sink computes the base64 checksum of a locked upload with
  base64 0.23.1, the release FerroSYS, FerroEHR, FerroTERM, FerroFED,
  FerroPIX and FerroBRIDGE already take (#562).
- The per-EHR sealing of every subject identifier takes aes-gcm 0.11.1. The
  stored form is unchanged, so a value sealed or a key wrapped before still
  opens. A failure of the operating system's random source while a key, a
  key id, a nonce or a store id is drawn is now the error `SealError::Random`
  instead of a panic: `SubjectKey::generate` and `seal::random_id` return a
  `Result`, a commit point's id comes from `random_id`, and each executor
  step mints its record uids from one seed it draws first
  (`ExecutorError::Mint`) (#563).
- FerroTASK moves to `ferrohealth-smart` 0.42.0, whose client credentials grant takes its scope as a typed scope set (#568).
- The store keeps the PROC 2.0.0 draft's execution records: `work_plan_execution`, `task_plan_execution` and `item_execution` replace `plan_instance` and `task_state`, the materialised copy of a plan is gone, and every runtime table names its work plan execution by `execution_id`. A record that names a patient is sealed whole under the subject's key, and the store writes a record only with the history events that record it. `ferrotask erasure run` and `erasure reconcile` report executions where they reported instances. Databases made before this change are recreated (#57).
- The openEHR crates move to 0.13.0, which reads a date-time literal with a numeric offset in an expression (#57).
- The PROC 2.0.0 draft's transition table names two more engine moves, and the engine's lifecycle table admits them: a sub-plan or hand-off that ended cancelled, abandoned or failed moves the task that started it, and a timeout ends a dispatch task that waits for its callback at once by the timeout's outcome, sending the target a cancellation (#58).
- `serve`'s scheduler claims due timers in batches of up to 64 in one statement and fires each batch in one transaction, with every effect and one firing mark for the whole batch. When an effect fails, the batch fires again with each timer under its own savepoint, so the failing timer stays unclaimed and the others fire. On two replicas over 500,000 armed timers, a burst of 5,000 timers due in the same second now fires at 4,739 a second with lag p99 987 ms, where it fired at 501 a second with lag p99 9.8 s. Each timer still fires exactly once when a replica dies mid-burst (#593).
- The retention purge keeps an evaluation result past its decision record period while a running work plan execution holds its `uid` in a context value, as the CDS 3.0.0 draft's evaluation service requires. Once no running execution holds it, the normal period applies at the next run. A context value that is a `HIER_OBJECT_ID` of a UUID keeps that UUID in the clear beside its sealed value (#603).
- The PROC 2.0.0 draft defines how an execution ends ("Ending an execution"): `cancel_execution`, `abandon_execution` and `replace_execution` cancel every task nobody started, every dispatch waiting for its callback and every started decision task. A sub-plan task follows its started plan, and a person's started task is held, abandoned only under `abandon_execution`. The task lifecycle admits the engine move as `ExecutionEnded`, which only cancels (#62).
- `ferrotask-server` gains the `harness` feature, which alone compiles
  `ChangeLane::with_cdr`, the seam that runs the change lane over a CDR
  client a harness built. The release build leaves it off, so every
  production change lane reads through the service identity's `ServiceCdr` (#620).
- Every execution scope now belongs to an execution record, named by its uid, instead of a plan path. Creating a work plan, task plan or item execution opens its scope inside the scope of the record that encloses it. Moving a record into an ended status or state leaves its scope in the same transaction and disarms every timer and subscription armed there (PROC 2.0.0 draft, "Timing and events", Arming). `timer::rearm` disarms an execution's open timers and arms a recomputed set in their place, which recovery uses after a restore. An idempotency key is unique among live timers only, so a key that a rearm frees can be armed again (#626).
- The engine builds on the `openehr-*` crates 0.13.1, a patch release of the openEHR family it already uses (#670).
- Breaking: a `SYSTEM_CALL` is checked against its system's signature on the PROC 2.0.0 draft model. The call names the configured system by its `service` and the operation by `operation`. Its `input_map` expressions and `output_map` variables are checked against the operation's inputs and outputs by BMM type conformance. In the `systems` setting, a signature names each type by BMM type name (`String`, `Iso8601_date`, `List<DV_CODED_TEXT>`) where it named a LANG `TYPE_DEF_*` class, and an operation declares its `outputs` beside its `parameters` (#671).
- The quickstart `compose.yaml` pulls its PostgreSQL from FerroTASK's GHCR mirror, `ghcr.io/ferrohealth/ferrotask-mirror/postgres:19.0`, at the same digest it pinned on Docker Hub, so starting it no longer depends on Docker Hub (#685).
- The automation policy reads each output's action class from the CDS 3.0.0 decision module and classifies the dispatches of PROC 2.0.0 dispatch tasks; an A2b worklist priority is a `task priority` code (`routine`, `urgent`, `asap`, `stat`) kept per task execution, and the store holds it so. Context variable names follow the PROC 2.0.0 draft's `[a-z][a-z0-9_]*` (#687).
- An A2b grant's GDPR grounds take the CDS 3.0.0 draft's `ART22_GROUND` and
  `ART9_GROUND` from `openehr-cds`, and the `automation_grant` table stores
  them in the draft's spelling: `contract`, `law` or `explicit_consent` for
  Art 22(2), and `explicit_consent` or `substantial_public_interest` for
  Art 9(2). Breaking: `automation::approval` no longer defines `Art22Ground`
  or `Art9Ground`, a caller imports them from
  `openehr_cds::draft::cds_3_0::module`, and a grant with a ground outside
  either enumeration is refused. A pre-v0.1.0 database is recreated (#701).
- The CDR port's commit carries new compositions only: FerroTASK can no longer write a new version of a composition or delete one, so it never changes a composition another party committed (#71).

### Removed

- The `[[keys.digest]]` and `[keys] current_digest` bootstrap settings, which keyed the earlier decision record's input digests. The decision record is sealed whole under the EHR's key, so no keyed digest is kept, and a configuration that still names either key is refused as unknown (#488).
- The GDL2 `is_a` terminology design: the engine's id-to-URI mapping with
  its shipped defaults and code URI prefixes, the binding classification
  and `is_a` evaluation, the version-less terminology port with its
  `$expand` and `$translate` calls, the testkit's fixture terminology
  adapter, the decision record's terminology notes and mapping versions,
  and the `terminology` runtime setting's `version`, `systems` and
  `translate`, which the setting now refuses. The setting holds the
  terminology server alone, and the `ferrobridge-term` adapter answers only
  the CDS 3.0.0 evaluation's terminology functions (#596).
- The upload manifest of declared action classes, the global work plan timeout, the customary time table, the built-in context variables and the camel-case spelling of a variable name, none of which the PROC 2.0.0 or CDS 3.0.0 drafts define (#687).

### Fixed

- The change-feed reader reads the reference CDR's erasure tombstones as the CDR writes them: an EHR's tombstone names the EHR and no versioned object, and a party's names the party. Before, the reader refused every real tombstone, so a deletion on the CDR never queued its erasure (#156).
- The Task Planning 2.0.0 draft states `CHOICE_BRANCH.Inv_id_valid`, the pattern
  its prose gives every branch id, and the definition loader refuses a branch
  id outside it under that invariant (#526).
- A `HOLD` opened because a person or a system called `cancel_execution`, `abandon_execution` or `replace_execution` records that caller as the source and actor of its `hold_opened` event, as the PROC 2.0.0 history rule "Attribution" asks. The engine's own exits and joins stay `system` and its timeouts `timer`, with no actor (#554).
- A CDS module's canonical form writes a real number, such as a `DV_QUANTITY` magnitude in a test composition, as RFC 8785 does, through `openehr-rm`'s RFC 8785 writer, where the loader refused it before (#574).
- Activating a work plan execution starts only its top-level plans, the plans that no `SUB_PLAN_TASK` or `HAND_OFF_TASK` names in `target_plan` (PROC 2.0.0 draft, `WORK_PLAN.top_level_plans`). Before this fix, activation created a task plan execution for every plan and reached its body, so a chain of 64 linked plans wrote 387 rows per execution (#610).
- The CDR declaration A2b needs is read at
  `{rest_root}/.well-known/smart-configuration` also when the REST root has a
  path, as the reference CDR's `/ferroehr/rest` does; before, the read asked
  a path the CDR does not serve and A2b never enabled (#634).
- The journal replay after a restore applies a retirement and a deployment
  version made in the lost window again, under the original entry, instead
  of stopping at the entry. The `deployment` journal entry now carries the
  version's settings, which the replay writes back (#659).
- An engine commit under the service identity is accepted by a CDR that checks the stated committer, such as the reference CDR with authentication on. The contribution now names its committer by the service identity's `client_id`, where it named "FerroTASK", which the CDR refused with `403` because its own committer for the client states no such name. The CDR still names the service identity's `AGENT` as the committer (#664).
- An item the engine reaches after a move, the next member of a sequential group or the next iteration of a sequential repeat, now arms its timers: its timeout with its `due_time`, the timers of its `start` and `exit` events and its `earliest_start` gate. Before, only the items an activation reached were armed, so a later member's timeout never fired (#717).
- A context variable declared `Real` reads its stored value: the number's
  decimal text is rounded once to a 32-bit float, and a number outside that
  range is refused. A condition that reads such a variable, a repeat's
  `until_condition` among them, now evaluates (#721).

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

