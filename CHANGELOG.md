<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Entries wait as fragments under `changelog.d/` until a release assembles them.

## [Unreleased]

## [0.0.12] - 2026-12-31

### Added

- An operator's retry of a waiting commit is a signed journal entry (`commit_point_retry`) that names the operator, the commit and the time. A refused retry writes nothing, and a retry is refused while the journal cannot be written (#1318).
- The quickstart runs a second work plan, for an invented patient whose EHR is at FerroEHR: `nurse` starts it and finishes its first task, which writes a note to the record as `nurse`. Without the scope for the record the note is refused. A timeout moves the plan on, and its last task stays open (#1432, #1434).
- A callback that would have ended a task's wait and is refused is kept with its time and refusal code, and the execution then stands in the operator's list of what needs attention until the task ends (`callback_refused`) (#1490).
- The console's list of held documents links each one to its execution, or names the decision record of a score, and says why it is held. A release asks for confirmation with the number of documents, and tells the operator to look at each patient's record first (#1491).

### Changed

- The console runs on laravel-rust 0.6.0 and `@ferrohealth/ui` 0.36.3 (#1439).
- The console believes `X-Forwarded-For` and `X-Forwarded-Proto` of a trusted
  proxy and no other forwarded header. A proxy that passes a client's
  `X-Forwarded-Host` along no longer lets the client choose the host of a
  redirect (#1439).
- **The quickstart's `family` profile runs FerroSMART 0.28.0** in place of 0.13.0, with FerroSMART's own console beside it at `http://localhost:8085`, which draws the pages a person decides on, such as the confirmation of a logout. It holds [seven security repairs of 0.26.1](https://github.com/FerroHEALTH/FerroSMART/releases/tag/ferrosmart-v0.26.1), [one of 0.27.0](https://github.com/FerroHEALTH/FerroSMART/security/advisories/GHSA-85x8-pfpr-jf27), [one of 0.27.1](https://github.com/FerroHEALTH/FerroSMART/security/advisories/GHSA-4qxr-48q4-qcpr) and [four of 0.28.0](https://github.com/FerroHEALTH/FerroSMART/releases/tag/ferrosmart-v0.28.0) (#1449).
  - `secrets.sh` makes the files its console needs.
  - **Start a quickstart you already run over,** because FerroTASK and FerroSMART each need a new database. It holds invented data only. Run `docker compose --profile family down --volumes`, download `compose.yaml` and `secrets.sh`, run `bash secrets.sh`, and start it with `docker compose --profile family up --wait`. Your browser then has to trust the new development CA.
  - With `compose.caddy.yaml`, Caddy also publishes port 8443, for FerroSMART's console.
- The quickstart's `family` profile runs FerroEHR 6.0.0-rc21 in place of 6.0.0-rc10 (#1457).
- The deployment guide names the scopes of every background call on the CDR in one table, the AQL poll, the engine's commits and the reads after a restore included. The end-to-end cases run each call at the reference CDR with exactly the scopes the table names (#1467).
- The store has no table `compiled_program` any more: nothing wrote or read it (#1470).
- **Breaking:** this release needs a new, empty database and a new, empty journal sink, because the store's tables changed in place. The definitions, approvals, deployments, settings, subscriptions, running plans, history and decision records of an earlier release are not carried over. Keep the old database, its sink and its keys together for as long as your retention period says (#1476).
- `ferrotask artefact check`, the answers of `POST`, `PUT` and `GET /deployment` and of a definition (`not_started`) and the definition's page in the console name every task of a work plan that this version does not start by itself: a decision task, a sub-plan task and a hand-off task, which stay available until a person acts on them, and a variable that a decision call would fill (#1492).

### Fixed

- The quickstart ends at a console that shows something: with the `family` profile an operator signs in and sees an invented work plan and its running rounds. Every release attaches `secrets.sh`, which makes the secret files `compose.yaml` reads, so starting it takes three commands. The quickstart has two invented administrators, because two people make a change of the roles or the CDR (#1432).
- The quickstart's console signs in at FerroSMART with a key of its own in place of a client secret. A `secrets` directory of an earlier release gets the new files when you run `secrets.sh` (#1432).
- A decision and the re-read of a watched variable read only entries about the patient. An allergy recorded about the mother, a foetus or a donor no longer counts as the patient's own; the evaluation says how many entries it left out (#1437).
- A decision and the re-read of a watched variable read only finished versions of a composition. A draft or an abandoned version is passed over for the finished one below it, and an inactive one is not read. When only a draft, an abandoned or an inactive version remains, the value is unknown, for a list too. A draft moves no plan, and a task cannot finish with an entry of an unfinished composition (#1438).
- Every stored query is named by the hash of its text, and a start registers those of the deployed definitions again. Register the new names at the authorization server if its client lists query names one by one (#1438).
- A draft that a form saved half way, without a composer or a language, no longer stops the evaluation. A composition the CDR names in a query and then does not give fails the evaluation, and is never read as "nothing recorded" (#1438).
- What to know before you upgrade: a deployed module with a path below an entry's `/subject` no longer loads, serves nothing and leaves an error in the log. An approved module can answer differently where drafts or entries about somebody else were read before. A running plan keeps the values it holds until they are read again (#1437, #1438).
- **A FerroTASK that watches no template asks the CDR nothing.** With no change feed reader set, each round of a new FerroTASK failed at the CDR until the first deployment. The position is kept, so the first round after a deployment reads from there. A restore whose store knows no template to read asks nothing either (#1458).
- **The service identity may register the stored queries it runs.** Its token asks for `system/aql-<name>.crs` where it asked for `.s`, under which a CDR that judges SMART scopes refused to store the query: the AQL poll, the lookup before an engine commit and the read of lost executions after a restore stopped at `403`. Allow the wider scope on FerroTASK's client at the authorization server (#1460).
- The scheduler, the callbacks and every other background call on the CDR ask for the scope of that call: the stored query they register or run, the operational template they fetch, and read on the compositions of the templates that run. Before, they asked for the change feed's scope alone, and a CDR that judges SMART scopes, such as FerroEHR, refused them with `403`. The replay of a restore fetches its templates the same way. The operator registers these scopes for the client; the deployment guide lists them (#1461).
- **The engine's commits are taken by a CDR that judges SMART scopes.** The commit lane asks for `system/composition-*.c`, which FerroEHR requires for the contribution the engine commits, with read on the templates it writes. Before, it asked for create on those templates alone, and each engine commit was refused with `403`. Allow the scope on FerroTASK's client at the authorization server (#1463).
- **The AQL poll reads the changes of the deployed templates.** It looked its templates up in a table no upload writes, so it never asked read on any and could see no change. It now takes the templates each artefact was uploaded with, and the read of lost executions after a restore does too (#1464).
- In the quickstart's family stack FerroTASK's client is registered for the scopes its background work asks for, and holds the grants `query_system_wide` and `commit_composition` at FerroEHR. The stack polls with AQL and no longer reads FerroEHR's change feed, which asks for the administrator's role (#1466).
- After a restore the engine no longer writes a composition again that a person deleted. It looks for its commit key in every version of a composition. Where the CDR shows none, each commit older than the restore is held with the class `restored` until an operator releases or discards it. EHRbase refuses this query (#1502), so no engine commit is written there (#1472).
- An unattended score is written once for the same data, module and value. A change read twice, a new task or a second replica writes no second one, and a score that a person deleted does not come back until its data, its value or the module changes. A value that was right before and is right again after another one is written again, so the newest score is the right one (#1472).
- A task and its execution say, in the operator API and in the console, that their document is not in the record yet while its commit is held or pending (#1472).
- Safe mode is left only when a server has read the whole journal sink, to the
  last entry it holds at that moment, the journal in it verifies, and every erasure in it is in force in the
  store. Before, safe mode could be lifted while a patient erased since the
  backup could be read again (#1476).
- In safe mode the server reads the whole sink by itself, and
  `ferrotask restore-report` says to which entry or why the lift is refused. The
  lift reads the sink's last entry alone, so a large sink no longer ends it with
  a `503` (#1476).
- A server that finds the sink empty, or without an entry the store published,
  enters safe mode (#1476).
- `ferrotask journal accept-gap` is the one way past a lost sink or an entry that
  does not verify. It takes a name, which nothing verifies, and a reason, and
  the journal and the restore report keep both. It closes the gap also when the
  store lacks an entry an earlier replay refused, and names that entry (#1476).
- `ferrotask erasure replay` needs `[keys] journal_certificates_file`, and queues
  every erasure in the sink whose patient the store can still read (#1476).
- A re-evaluation beside an erasure leaves no commit point under the destroyed
  key, and a commit point that does not open is set aside alone with its reason.
  Before, one such point stopped the commits of every patient. When the
  key-encryption key itself is wrong, the lane says so and sets nothing aside (#1477).
- A halt no longer waits behind an erasure that waits for a re-evaluation or for
  an operator's discard (#1477).
- After a change of the key-encryption key, the commit points of the patients
  under the former key wait in `commit pending`, and the others are committed (#1477).
- The operator's list of waiting commit points names the execution or the
  decision each came from (#1477).
- A commit that reaches the CDR after its patient was erased is named by its id
  in the log and in the journal, and is never written a second time (#1478).
- `[keys] journal_certificates_file` holds the certificates of retired journal
  keys beside the one in use, so the entries a former key signed still verify
  after a key change. Before, the file took one certificate per role, and a
  restore refused every entry under the former key, erasure requests included (#1485).
- The replay after a restore stops at an entry whose key has no certificate in
  that file, and applies it and the entries after it in their order once the
  certificate is there or a person accepted the entry by name. Until then the lift
  and the restore report name the entry, its key, and how many patients whose
  erasure comes from that entry on can still be read. Before, it refused the
  entry and went on, so a halt under a former key was lost (#1485).
- A CDS Hooks answer says what the evaluation left out: one card of indicator `info` with the number of unfinished or inactive documents and, where the patient has no finished entry of their own, of entries about somebody else, and no clinical value. When a rule could not decide because of an unfinished or inactive document, the card says that no advice could be given. The card comes back at each call while such a document stands. A call that left nothing out carries no such card (#1488).
- A person can finish a task that writes a composition to FerroEHR; it was answered `502`, `P-CDR`. A deployment of a plan that names a template, and a start for each one deployed before, now registers the stored query that every commit asks the CDR first. The committer names the person by the issuer and subject of their token alone, since FerroEHR refuses one that states a `type` it does not hold (#1505).
- A call of a person that the CDR or its authorization server refuses for a missing scope says which one and where it is set. Under a `scope_ceiling` that is too narrow a deployment or a commit answered `502` without a reason. Nothing is written then, and the start and the background work go on (#1505).

### Security

Shipped with functional changes because: before v0.1.0 only the newest release is supported and there is no maintenance branch, and every release needs a new database, so a release for the repair alone would ask for the same upgrade twice.

- **The log no longer holds the whole address of a subscriber or of another system FerroTASK could not reach.** Such an address can carry a key, and 0.0.5 to 0.0.11 logged it with its path and query. Now the line names the host and the causes alone. Search the logs you kept and replace each key you find, as the advisory says (GHSA-534c-7fpq-923q). The compose file sets `log_error_verbosity=terse` for PostgreSQL, whose log then names a refused row by its table and constraint, without its values (#1456).

## [0.0.11] - 2026-12-24

0.0.10 was tagged and never published: its release stopped at the time limit
of a measurement (#1421). 0.0.11 is that release, and everything under 0.0.10
below is in it.

### Changed

- **Breaking:** before you upgrade from 0.0.9, read the two breaking entries
  of 0.0.10: with more than one SMART issuer you name `[auth]
  described_issuer`, and the console logs through the same log as the server,
  so it no longer reads `LOG_CHANNEL` (#1421).

## [0.0.10] - 2026-12-24

### Added

- `compose.caddy.yaml` and its `Caddyfile`, attached to every release, serve
  the quickstart's console, API and sign-in over HTTPS on one host name, with
  Caddy as the only service that publishes a port (`docs/https.md`) (#1403).

### Changed

- **Breaking:** with more than one SMART issuer FerroTASK refuses to start until
  `[auth] described_issuer` names the one that
  `/.well-known/smart-configuration` describes (#1409). An issuer whose key set
  is a `jwks_file` does not count, and with one issuer nothing changes.
- **Breaking:** the console logs through the same log as the server. A line
  names the template of a route and no longer the path, and the log goes to
  standard output, as JSON in the image. `LOG_CHANNEL` and the framework's
  other channels are no longer read, and the `OTEL_*` variables no longer
  export traces from the console, whose spans named the path. `LOG_LEVEL`,
  `RUST_LOG` and `LOG_FORMAT` keep their meaning (#1404).
- FerroTASK builds on rustls 0.23.49 (#1396). A rustls server from that
  release picks the key exchange group by its own rank, whatever order the
  client lists: a post-quantum group first, then P-384, then X25519 and
  P-256. FerroTASK's listeners agree on X25519MLKEM768 with every client
  that offers it. Its clients still offer X25519MLKEM768 first, then X25519,
  P-256 and P-384, and agree on X25519MLKEM768 with every peer that supports
  it. With a classical peer the group is the peer's choice, P-384 from a
  rustls peer that supports it. `docs/post-quantum.md` states both.
- The console runs on laravel-rust 0.5.0 (#1404).
- The console's pages load only the components they draw (#1413). The first
  visit to the sign-in page loads 300 kB instead of 448 kB (zstd).
- FerroTASK takes `ferrobridge-term` 0.38.1 (#1385). What a terminology query
  sends does not change.

### Fixed

- A form the console refuses goes back to its own page and shows its errors
  there, with several tabs open too (#1399). It could go to another page.
- Behind a proxy that ends TLS, a refused form in the console goes back to its
  own page over `https`. Name the proxy in the console's new `[server]
  trusted_proxies`. It is empty by default, and a forwarded header from any
  other address is ignored (#1403).
- A sign-out from the quickstart's console works. It never did: the console's
  sign-out address was registered wrong at FerroSMART, and Keycloak did not
  know the way back to FerroSMART. After Log out you confirm at both and come
  back to the console's own page. A quickstart you already run keeps the old
  registration, so apply the console's client again and start Keycloak anew (#1405).
- FerroTASK serves `/.well-known/smart-configuration` below `[auth] public_url`
  (#1409). The console reads it on an EHR launch, which could not succeed
  without it. The document names the endpoints of the authorization server
  `[auth]` trusts and FerroTASK's scope capabilities.
- A long dialog or side sheet of the console keeps its title and its buttons in
  sight on a small screen (#1413).

## [0.0.9] - 2026-12-21

### Added

- The console has a definition's page for a work plan, a task definition or
  a decision module, opened from its row in the definitions lists. Its
  Overview shows the facts, the purpose and the next step the version's
  state allows, with the digest a release candidate's signer signs; a task
  definition or decision module also lists the work plans that use it.
  Approvals lists the approval, retirement, grant and withdrawal records and
  marks the ones in force; Automation shows the load report, each engine
  move named by its plan item with whether a person confirms it, and the
  grants in force; History lists every loaded version of the definition and
  the records of this one (#1289).
- `GET /definition` names each artefact's `lifecycle_state`, the state it is
  in now after any `set_lifecycle_state` move, and takes `kind` (`tp` or
  `cds`) beside the `list_definitions` filters, so the decision modules list
  apart from the Task Planning definitions (#1383).
- The console's definitions lists: All definitions, Work plans, Decision
  modules and Task definitions, each with its kind tabs, a lifecycle filter,
  its order and pages, and no execution or patient data on them (#1383).

### Changed

- The console uses `@ferrohealth/ui` 0.28.0, whose data table pages a list
  with no known total: the Executions list, an execution's history and the
  definitions lists show the page number, Previous and Next, and a page size
  of 25, 50 or 100 rows the reader picks (#1366).

## [0.0.8] - 2026-12-21

### Added

- The REST API runs a decision module's test cases: `POST /test_report` for
  a module that is not loaded and `GET /definition/{module_id}/test_report`
  for a loaded one, the CDS draft's `run_tests`. Each answers the
  `TEST_REPORT` of every case with its differences in the order the case
  runs and its `EVALUATION_RESULT` as the trace, reads no EHR and stores
  nothing. A terminology question no fixture of a case answers now fails
  the case, as the draft's "How a case runs" requires (#1301).
- The operator API lists only the executions that need attention with `GET /work_plan_execution?attention=true`: a commit point `held` or in `commit pending`, or, while the execution runs, an overdue timer, a `failed` item no retry answers or a `pending` proposal. `GET /execution_count` counts the executions in `active`, those that need attention and those ended since `ended_since` (the start of the UTC day by default), names no execution and writes no access record (#1302).
- `GET /definition?dependency=<DEFINITION_ID>` lists the definitions whose `dependencies ()` name that identifier, such as the work plans that use a task definition, each under the caller's own plan scope. A load records its definition's dependencies in its signed journal entry, and a replay restores them (#1302).
- The operator API's `GET /work_plan_execution/{uid}` serves the execution's proposals and holds: of a `PROPOSAL` its `kind`, `transition`, `state` and times, of a `HOLD` its `cause`, `outcome`, `state` and times, each with the uids that link it to its target. A proposal's `source`, `branch_id`, `priority`, `arguments`, `basis`, `results` and `decided_by` are never served (#1327).
- A definition's load report (`GET /definition/{id}?view=load_report`) and an approval's answer name each engine move of a work plan or task definition (a start, an exit, a choice, a repeat's end, a dispatch and a task's priority) with its JSON pointer, the `confirmation` in force, whether a person confirms it because it reads a patient-derived variable, and whether an authorisation of the implementation lifts that, which holds only for a priority. Breaking for `ferrotask-operator-api`: `LoadReport` gains the required `moves` member, with the new `Move` and `MoveKind` types (#1328).
- A work plan's load report records a priority move for a task that states no priority of its own and takes the one of the task definition it refines, at the task's JSON pointer: a person confirms it, unless an authorisation lifts that, when the definition's expression reads a patient-derived variable of the plan (#1343).
- The console's Executions list opens on the executions that need attention,
  beside the Active, Ended and All tabs (All filters by status), each page
  reached by the continuations the operator API gives. An execution's page
  names each open item past its due time and each failed item no retry
  answers, with its first ten events; its history and its records (item and
  plan executions, proposals and holds) have pages of their own, and no
  subject, EHR, owner, performer or value is shown (#1370).
- The console's Queues page lists the commit points in `commit pending`, which
  an operator retries at once, and the held ones, which an operator releases
  or discards with a reason recorded per point. The Overview's rows open the
  execution or the queue they name, and the command menu opens an execution
  by its whole uid (#1370).
- The operator API serves the figures the console's Overview draws:
  `/execution_count` adds the open tasks of the active executions and those
  offered and not claimed, the new `/daily_count` counts the executions
  created, the commit points committed and the cards issued and accepted on
  each of the last 1 to 90 days in `locale.time_zone`, and each listed
  execution that needs attention names its first condition, since when and
  the task by its name in the definition, with its due time (#1377).
- The console's Overview shows open tasks, today's cards, each execution that
  needs attention by its task and due time, a chart of the executions started
  per day over 7, 30 or 90 days, and a Health card with the commits of today
  (#1377).

### Changed

- The console uses `@ferrohealth/ui` 0.27.0: on a phone a page's primary
  action sits after its content, a long word in a page title wraps, and a row
  of the Executions list keeps its work plan, version and attention on one
  line (#1366).
- The console is rebuilt as a Laravel for Rust app with Inertia and React,
  drawn with FerroUI's `@ferrohealth/ui` on the family's approved
  design. A person signs in by SMART App Launch 2.2.0 as before and reaches
  the Overview: the executions that need attention, the active executions,
  the commit points waiting, the cards per decision module with their
  accepted share, the state of the commit, dispatch, timer, callback and
  journal lanes, and the oldest executions that need attention, each part
  read on its own under the person's token and drawn as its failure when
  the server refuses it. Preferences, Help, the sign-in pages and the
  not-found page are built; the definitions, executions, work plans,
  decision modules, operations, settings and audit pages follow on the same
  stack. Breaking: the console takes `APP_KEY` and `APP_URL`, listens where
  `SERVER_HOST` and `SERVER_PORT` say, and reads `[site]` in place of
  `[server]`; its image holds the page bundle under `/app` and probes
  `GET /up`, and `ferrotask-console` with no argument serves (#1368).

### Fixed

- `GET /definition` takes the PROC 2.0.0 draft's `list_definitions` filters
  `namespace`, `concept`, `class` and `lifecycle_state` beside
  `dependency`, each combined with the others, the sort and the page, and
  reads them through the store's indexes. A value the draft's identifier
  grammar or its five lifecycle states refuse answers `400` `P-REQUEST` (#1312).
- `GET /definition` applies the caller's grant before `offset` and
  `fetch` page the list, so every page but the last holds `fetch` readable
  definitions and a short page ends the listing (#1323).
- The loader type-checks a task's and a task definition's `priority` as a `Terminology_code` under rule D4, so an ill-typed priority is refused at load. The PROC profile admits a code in the openEHR form only as `[openehr::<code>]` for the four `task priority` codes (`routine`, `urgent`, `asap`, `stat`) and refuses every other one; the CDS profile is unchanged. Crate users: `ferrotask_engine::expression::check` and `ferrotask_tp::source::ExpressionCheck::check` take the admitted `openehr` codes, and `Priority` moves from `ferrotask_engine::worklist` to `ferrotask_tp::priority` (#1342).
- The engine reads a context variable by its bare name only, as the loader does (PROC 2.0.0 draft, "Plan data context"); an expression that writes `$name` is refused. The TP conformance cases read every variable by its name, and the store's case runner refuses a case whose definition the loader refuses under rule D4 (#1353).
- Loading a work plan type-checks the priority each task takes from the task definition it refines against the plan's context (rule D4), so a plan that lacks a variable the inherited priority reads is refused at the task, before the engine would evaluate it (#1354).

## [0.0.7] - 2026-12-17

### Added

- The console signs in by SMART App Launch 2.2.0: the standalone launch at `/login` and the EHR launch at `/launch`, which an EHR or portal registers as the console's launch URL. The console takes an EHR launch only when `iss` is FerroTASK's `[auth] public_url` and its SMART configuration names the console's authorization server, asks for no patient context and keeps none a token answer carries. Breaking: `[oidc.launch] audience`, the server's `[auth] public_url`, is required beside `[oidc]`, and `[oidc] scopes` refuses `launch`, `launch/` and `patient/` scopes (#1063).
- The console's definitions area has authoring forms: an author writes a
  work plan, a task definition or a decision module, or a new version of a
  loaded one, in FerroUI's tree form over the draft's definition model.
  Check runs the dry run and draws each refusal on the field its JSON
  Pointer names, with its code; Save checks again and loads it. The console
  records the signed-in person as the author or as a contributor, and the
  lifecycle state the identifier's version modifier requires (#1077).
- The console's artefact page carries the artefact's lifecycle and its approval records. It draws the lifecycle state the artefact's tag names, with its digest, and offers the moves the drafts admit from it: `rejected` and, from `published`, `deprecated` by `set_lifecycle_state` under `If-Match`; a new release candidate or development version loaded under the identifier its state requires; and the upload of the published version a trusted signer made of a release candidate. A draft is approved by confirming the class of each output and operation its load report names, and an approved artefact takes an automation grant on its score outputs or plan items with the controller's GDPR basis, or the withdrawal of a grant in force. A refused change draws the page again with each `openehr_proc` or `openehr_cds` code the server named, such as `P-STATE`, `P-POLICY`, `D9` or `L-SIGNATURE`. `ferrotask-operator-api` gains the `artefact_change` module, the bodies of a lifecycle move and of an approval, grant or withdrawal, which the server reads. Breaking: `Art22Ground` and `Art9Ground` live in `ferrotask_operator_api::artefact_change`, and `ferrotask_engine::governance` takes them from there (#1078).
- `ferrotask artefact sign` signs a `release_candidate` work plan, task
  definition or decision module as its `published` version, with an
  ML-DSA-65+Ed25519 OpenPGP key or an ML-DSA JWS key. It refuses another
  state, a digest other than the console's, an approver the description
  names as author and a module with no or a failing test case, and writes
  the identifier without its modifier, the digest, the signature and the
  approval. `[[keys.artefact_trust]]` and `artefact check --trust` also
  read an ML-DSA-65+Ed25519 OpenPGP certificate (#1081).
- `ferrotask keys publication-key --format openpgp|jws --signer <namespace>`
  makes a signer's publication key for `artefact sign`: an
  ML-DSA-65+Ed25519 OpenPGP key or an ML-DSA-65 JWS key, written to a new
  owner-only file, with its certificate or JSON Web Key in the form
  `[[keys.artefact_trust]]` reads (#1176).
- An approver retires an approved artefact from its page in the console's definitions area, with a reason and a risk assessment reference, through `POST /definition/{id}/retirement`. The retired artefact stays readable and offers no lifecycle move, approval or grant, and every refusal the server gives is drawn with its code and the posted fields kept. `ferrotask-operator-api` holds the retirement's wire type, `artefact_change::Retire`, which the server reads (#1201).
- The authoring forms draw the members a definition inherits from BASE
  `AUTHORED_RESOURCE`: its family identifier, change control, annotations
  and translations, and every member of its description and of each
  description in one language, such as the title, copyright, licence,
  keywords and the tables of references and other details, each a keyed
  table whose entries hold a key and a value. Two entries of one table with
  the same key are refused on the second (#1216).
- The authoring forms draw every member of a definition that holds an
  openEHR RM object, against its RM 1.2.0 class: the name, identifier,
  links, archetype details and feeder audit of a task plan and of every
  plan item, coded texts, party references with every kind of object
  identifier, URIs and schedules, an entry action's prototype entries, a
  test case's compositions, and an RM data value used as a test case input
  or expected output, and a terminology code value takes the version of
  its terminology. Every definition the drafts' models read now opens
  in its form; one that does not read is refused with its own notice in
  place of the notice that the forms do not edit some of its parts (#1216).
- The decision module form draws the whole of the CDS 3.0.0 draft's module
  model: inputs, parameters and imports, named definitions and functions,
  decision tables, rule sets, actions, cards with their suggestions and
  links, evidence, code systems, value sets and codes, pinned digests, and
  the module's own test cases with their inputs, terminology answers and
  expected outcomes. A value of any type is a number, a yes or no, a text,
  a terminology code or a date, time or duration. The compositions a test
  case reads wait on a FerroUI component that draws an RM object against
  its template (#1216).
- The work plan and task definition forms draw the whole of the PROC 2.0.0
  draft's definition model: choice groups and branches, every task kind,
  timers and the other plan events, start, exit, timeout and repeat
  specifications, external and parameter variables with their data
  requirements, query, system and decision calls, performers, entry actions
  and data sets. Each field is keyed by its draft attribute, so a dry-run
  refusal lands on it. An entry action's prototype entries wait on a FerroUI
  component that draws an RM object against its template (#1216).
- The console draws a work plan as its plan graph, from FerroUI's plan graph
  over the PROC 2.0.0 draft's definition model: each task plan a box, its
  groups, choice branches and discretionary items its tree, each task's
  definition a link, each item's repeat and exit a line, and each sub-plan
  and hand-off an arrow to the plan it names. A work plan's artefact page
  draws the definition alone, and an execution's page draws that execution's
  states over it, the chosen branch marked. `ferrotask-operator-api` gains
  `artefact::Described`, the artefact with its definition as
  `GET /definition/{id}` answers it (#88).
- The console's screenshots: every page in the light and the dark theme,
  taken in headless Chrome by the `screenshots.yml` workflow over the
  drafts' worked examples and committed under `docs/screenshots/console/`.
  The README's introduction shows the execution page over its plan graph
  (#89).

### Changed

- The operator console is drawn in FerroTASK's own brand theme, Emerald &
  Iron, which FerroUI 0.6.12 ships (#1052).
- The console authenticates to its authorization server by `private_key_jwt` (SMART App Launch 2.2.0, Client Authentication: Asymmetric) when `[oidc]` names `private_key` or `private_key_file` and `kid`, through `ferrohealth-session` 0.43.0 and `ferrohealth-smart` 0.45.0. The `cds_clients` runtime setting reads each `algorithms` entry as a registered JWS algorithm name, so `none`, an HMAC name or an unknown name does not read, and the refusal names the entry's field path (#1064).
- The operator console builds on FerroUI 0.6.14 (`ferrohealth-ui` pinned
  `=0.6.14`), which carries the plan graph, the FerroTASK brand theme, the
  tree form the authoring forms draw and the shaped tree form member they
  draw RM objects with (#1065, #1077, #1216).
- The console's artefact pages are the definitions area: the artefacts with their state, hash, authors, approvals, grants and load report, at `/definitions` and `/definitions/{id}`, under their own navigation group. An author with the `plan-` or `module-` scope and no operator role reaches them, and every error page offers the way there. The artefact list sorts by upload time, declared identifier or kind from its headers, posted and kept out of the URL. `GET /definition` takes `sort` (`uploaded`, `definition` or `kind`) and `order` (`asc` or `desc`), and refuses any other value with `400`. Breaking: the console's `/artefacts` addresses are gone (#1076).
- The dry run of `POST /definition?dry_run=true` answers the drafts'
  `VALIDATION_REPORT` in its canonical JSON: it carries `"_type":
  "VALIDATION_REPORT"`, and a definition or module that would load answers
  no `refusals`, `pointers` or `messages` list. A client that read the three
  empty lists reads an absent list as empty (#1077).
- The quickstart `compose.yaml` serves the REST API. The server takes its
  service identity and token exchange at FerroSMART, a key-encryption key,
  a lookup key and an access record lane to Blaze, its audit record
  repository, each from a secret file the header makes. The `console`
  profile is renamed `family`: FerroSMART 0.13.0 serves over TLS from the
  development CA as the authorization server of the console, the server
  and FerroEHR, which now takes FerroSMART's tokens alone. Make the new
  secrets, apply the server's client document and grant its service
  identity at FerroEHR as the header says (#1158).
- The change lane reads the CDR as the server starts, then every
  `poll_interval_seconds`, so a commit made while the server was down is
  applied at once. The re-evaluation lane reads each mark's subject key
  inside its drain's transaction (#1163).
- The quickstart's PostgreSQL in `compose.yaml` and the test images come
  from the family mirror, `ghcr.io/ferrohealth/mirror/<Docker Hub path>`,
  with the same tags and digests, and FerroTASK publishes only its
  `ferrotask` and `ferrotask-console` images (#1180).
- FerroTASK takes `ehds-logging` and `ihe-atna` 0.50.0 and `ferrobridge-term` 0.38.0, so its audit crates and its terminology client build on the same `ferrohealth-openpgp-pq` 0.2 and `ferrohealth-smart` 0.45 lines as the rest of the server, with one rPGP in the build. What an audit record carries and what a terminology query sends do not change (#1185).
- The change lane makes the subject keys a page of commits needs inside
  the page's own transaction, in one statement for the page, so a page
  that rolls back leaves no key and a page of many events no longer costs
  a transaction per event (#1199).
- The perf arm's settle waits for the database to stay under the idle
  limit for at least the longest lane interval of its server, read from
  the server's settings, before the gate's idle phase starts (#1200).
- `ferrotask-operator-api` holds the five lifecycle states of an artefact as `lifecycle::LifecycleState`, with the drafts' spelling as its serde form, and the console and the CDS loader read them from there. Breaking: `ferrotask_cds::lifecycle` is gone; a caller reads `ferrotask_operator_api::lifecycle::LifecycleState` (#1202).
- The change lane writes the reevaluation marks of a run of commits in one
  statement inside the page's transaction, as it makes the run's subject keys (#1211).
- A deployment checks the lifecycle state of the definition it names: its latest `set_lifecycle_state` move, or the state its description declares. A work plan deploys only in `published` or `release_candidate`, the states `create_execution` admits, and any other answers `409` with `P-DEFINITION`, for a new deployment and for a new version of one. A decision module deploys in `development`, `release_candidate` and `published`. A `rejected` module is refused with `L-LIFECYCLE-REJECTED`, and a module moved to `deprecated` takes no new deployment (`L-DEPRECATED`). `create_execution` and `replace_execution` read the same state, so a plan moved to `deprecated` or `rejected` starts no execution, and their refusal of a definition that is not loaded or not usable answers `P-DEFINITION` (#1217).
- At shutdown `serve` stops the journal publisher through its stop channel
  and waits for it within `server.shutdown_timeout`, as it does every other
  lane, so a publication pass in hand finishes (#1237).
- A sign-in or SMART launch the console stops (an EHR launch with no
  `iss` or `launch`, an `iss` FerroTASK does not trust, a callback whose
  state does not match) is drawn as a console page with its heading, its
  status and a way back to the sign-in, keeping its HTTP status (#1282).

### Fixed

- At start, the change lane and the CDR declaration reader wait for the
  replica's first read of the runtime settings. The change lane's first
  round then reads the change feed as the reader the `cdr` setting names,
  where it fell back to the AQL poll and waited two poll intervals, and the
  declaration reader asks the CDR the settings name, where A2b stayed
  suspended for a capability interval (#1163).
- The REST API exchanges a person's token for the CDR when a request first
  reaches the CDR, at most once per request, so the settings and other routes
  that never reach the CDR answer at first start, before the `cdr` setting
  names a scope ceiling. A route that reaches the CDR with no ceiling still
  answers `502` with `P-CDR` (#1193).
- `GET /worklist` and `POST /worklist` answer a CDR failure while a page
  rechecks a proposal or probes which EHRs the caller reads with `502` and
  `P-CDR`, carrying the CDR's `upstream_status`, `refusal_class` and
  `cdr_request_id` where it gave them. A store failure still answers `503`
  with `P-UNAVAILABLE` (#1197).
- The evaluation service's routes answer a CDR failure of their access
  check with `502` and `B-CDR` carrying the CDR's `upstream_status`,
  `refusal_class` and `cdr_request_id` where it gave them, as every other
  route does (#1198).
- An execution of a definition whose lifecycle state is none of the five is refused with `P-NOT-APPROVED`: the approval check fails closed on a state it cannot name (#1219).
- A decision module moved by `set_lifecycle_state` is evaluated in the state the move set. A module moved to `rejected` serves no CDS Hooks service, is read by no re-evaluation, and a decision call naming it answers `R-MODULE`. A module moved to `deprecated` is still evaluated, and each result records `module_deprecated` (#1225).
- Each refusal of `create_execution` and `replace_execution` answers its own code. A halted definition answers `409` with `P-NOT-DEPLOYABLE`. A subject of another kind, or one whose EHR does not fit, answers `422` with `P-SUBJECT`. A replacement with the version the execution runs answers `P-STATE`. A history event the engine built and the model refuses answers `500` with `P-FAILED`. A parameter that is missing, unknown, ill-typed or supplied twice still answers `P-PARAMETER` (#1226).
- At start, the scheduler, the journal publisher, the commit, recovery,
  dispatch and subscription delivery lanes wait for the replica's first
  read of the runtime settings, as the change lane and the CDR declaration
  reader do, and a stop while they wait ends them. While the settings
  cannot be served, a lane paces and bounds its rounds by the settings
  schema's defaults, and the commit lane refuses `cdr` settings that form
  no retry backoff (#1230).
- A person's CDR call while the replica cannot serve its runtime settings
  answers `503` `P-UNAVAILABLE` ("the runtime settings cannot be served"),
  and a CDS Hooks call `503` with `Retry-After`; with the settings served
  and no scope ceiling it answers `502` `P-CDR` as before (#1235).
- A stored `change_feed_reader` name that names no reader stops the change
  lane's round with a logged error; the lane no longer polls by AQL in its
  place. The settings validation refuses such a name at `change_feed_reader` (#1236).
- A `Terminology_code` is read and written only as the BASE class
  (`_type` `Terminology_code`, a terminology name in `terminology_id`, the
  optional `terminology_version` and `uri`), as the drafts now define it. A
  `CODE_PHRASE` where a `Terminology_code` is declared is refused in a
  definition, a decision module, an evaluation request and a context value,
  and so is a `uri` that is no RFC 3986 URI or a terminology name with a
  version part. An evaluation writes a code reference with its code
  system's first `openehr_ids` value and version, and a module whose code
  reference names a code system with no `openehr_ids` value is refused with
  `L-TERM-REF`. The console draws a language with every member of the class,
  so a definition whose language carries a version or a `uri` opens (#1241).
- A context value, a supplied parameter and a deployment parameter of an
  `Iso8601_date`, `Iso8601_date_time`, `Iso8601_time` or `Iso8601_duration`
  type read only as the object `{"_type": "Iso8601_…", "value": "…"}`, and
  a plain string is refused as ill-typed. A temporal argument a call sends
  is written in the same object form (#1249).
- A decision module that leaves out a mandatory member is refused with
  `L-JSON-SHAPE` at the member's own JSON pointer, such as
  `/lifecycle/experimental`, not at the object that lacks it (#1261).
- The console's navigation marks one entry as the current page: the entry
  of the page's own area, so an execution marks Instances and an authoring
  form Artefacts, and none on Your preferences or a page that does not
  exist. Instances was marked on every page (#1263).
- An approval's row on an artefact page names, under Covers, each output
  it confirms with its action class. It showed the number of templates the
  approval was made against (#1264).
- A task priority that follows a context variable read as a
  `Terminology_code` with a `uri` keeps that `uri` when the engine applies
  or proposes it; a code read without one is written without one. The `uri`
  was dropped (#1272).
- A new work plan, task definition or decision module form starts with its
  original language filled: the ISO 639-1 code of the console's language,
  `en` when it has none, as a BASE `Terminology_code` (#1277).

## [0.0.6] - 2026-12-16

### Added

- The operator API reads what the console shows beside the instances:
  `GET /deployment` lists the deployments at their latest version with the
  automation ceiling in force, `GET /queue` counts the commit points, the
  dispatch lane, the event deliveries and the journal outbox and reports the
  scheduler's armed, overdue and firing timers, `GET /acceptance_rate` counts
  the cards each decision module issued and the feedback that accepted or
  overrode them, and `GET /operator_action` pages the signed journal's
  entries with the person who took each step. Each needs
  `user/admin-operator.r` and the operator role and carries no patient
  identifier, clinical value, subject key, reason or CDR error body. The
  artefact listing, approval records and load report of the REST API are
  typed in `ferrotask-operator-api`, and the load report always carries its
  `outputs`, `dispatches`, `a2b` and `refusals` members (#1046).
- The operator API's four lists take `sort` and `order` query parameters, each from a closed key set the OpenAPI document names, and refuse any other key or direction with `400`: the executions by `created` or `status`, the deployments by `deployment`, `definition` or `time`, the acceptance rates by `definition`, `cards`, `accepted` or `overridden`, and the operator actions by `sequence` or `signing_role`. An execution listing's continuation names the execution's status beside its creation time and uid. The console's listings draw FerroUI's sortable headers and post the sort, which never reaches a browser URL (#1055).
- `POST /definition?dry_run=true` validates a decision module as it
  validates a work plan or task definition: every load check of the CDS
  3.0.0 draft runs and the answer is the `VALIDATION_REPORT` of each
  failing check's `L-` code, JSON pointer and message, with nothing stored
  or journalled. The CDS draft defines the operation, `validate_module`,
  its report and its REST binding (#1061).
- The operator API lists each commit point in `commit pending` or `held` at `GET /ferrotask/operator/v1/commit_point`, filtered by `state` and paged by `offset` and `fetch`. Each point shows the CDR status, the typed refusal class and the request id of its last attempt, its attempt count and, for a pending point, its next attempt. No point names its EHR or composition, and none carries a CDR error body. The console's queues page lists the points under the queue depths, with a pager (#1066).
- `DELETE /deployment/{version_uid}` withdraws a deployment at its latest
  version under `If-Match`, with the `d` permission of the deployed
  definition's `plan-` or `module-` scope, and answers `204`. The
  withdrawal is the deployment's next version, written with its journal
  entry and kept in its history as `deleted`; the deployment then serves no
  evaluation, CDS Hooks service or re-evaluation, takes no further version,
  and its read answers `204`. A deployment withdrawn already answers `400`,
  a path naming a version that is not the latest `409`. A store made before
  this change is recreated, since the `deployment` table gains a column (#1068).
- `OPTIONS /ferrotask/rest/openehr/v1` answers the ITS-REST 1.1.0 System API conformance manifest (`Options`) with no token: the product, its running version, the vendor, the ITS-REST release, the drafts' revisions with the conformance classes claimed in `conformance_profile`, and the top-level resources the REST API serves in `endpoints`. It is the one route the access table opens without a token (#1069).
- `ferrotask-console --version` reports the commit the build was made from, and the release lane refuses a console binary that does not carry it. The release plan holds the console crate to the product version, and `scripts/security/scan-images.sh` scans the console image beside the server's, skipping an image no release has published yet (#1146).
- The quickstart's `console` profile runs FerroEHR 6.0.0-rc10, the reference CDR, over TLS 1.3 under the development CA, on its own PostgreSQL that it reaches over verified TLS 1.3 (#1158).
- The operator API under `/ferrotask/operator/v1`, described by
  `openapi-operator.json`: an operator lists the work plan executions, reads
  one with its task plan and item executions, and reads its history, with
  `user/admin-operator.r` and the operator role. No answer carries a patient
  identifier, a clinical value or a context value, and each view stores an
  access record naming the operator, the patient summary category and each
  EHR it showed, or answers `503` and shows nothing. The documents and every
  runtime settings group schema are the new `ferrotask-operator-api` crate,
  which links serde alone (#85).
- The operator console, the `ferrotask-console` binary on FerroUI with
  sign-in through `ferrohealth-session`. An operator lists the work plan
  executions, reads one with its plans, items and history, proposes,
  approves, refuses and withdraws settings changes, names the operator role
  at first start, and sets and lifts halts and releases or discards held
  commit points. The operator also reads the artefacts with their approvals,
  grants and load report, the deployments with the automation policy in
  force, the work queues with the scheduler's health, the acceptance and
  override rates per decision module, and the audit of operator actions.
  Each call carries the operator's own token, so the server checks every
  scope and role; no page shows a patient name, identifier, EHR id or
  clinical value, or an error body of the server's. The halt and settings
  change documents move to `ferrotask-operator-api`, which the server and
  the console share (#87).
- Each release publishes the console image `ghcr.io/ferrohealth/ferrotask-console` for `linux/amd64` and `linux/arm64` on distroless static, built from the attested musl `ferrotask-console` binaries, with SLSA provenance and an SBOM per platform. It is scanned by the same gates as the server image. The `ferrotask-console` binaries ship as release assets beside the server's. The quickstart `compose.yaml` starts the console under its `console` profile (#90).
- The quickstart's `console` profile runs FerroSMART 0.12.2, pinned by digest, as the authorization server of the console and the server, with the console registered there as a confidential client. The quickstart adds no upstream OpenID Connect provider, so the console offers no sign-in until you add one and set its `[oidc]`, and no user holds patient access (#90).
- The quickstart's `console` profile signs a person in end to end: Keycloak 26.8.2, at the image and in the mode FerroSMART's own quickstart pins, is FerroSMART's upstream login, with an invented user `operator` and no user with patient access, and the console runs with its `[oidc]` section pointed at FerroSMART (#90).

### Changed

- `fhir-types` 0.10.0, `ferrobridge-term` 0.37.0, `ferrobridge-fhirpath` 0.13.0, `ehds-logging` 0.49.0 and `ihe-atna` 0.49.0, which move together so the build links one `fhir-types`. The terminology adapter's and the audit lane's behaviour is unchanged (#1034).
- The OpenAPI document lists every problem type a refusal answers with: the `Problem` schema's `oneOf` gives each type its URI under `https://ferrotask.eu/problems/`, its fixed title and its status, as RFC 9457 section 4 asks of a problem type definition (#1038).
- The store wraps each per-EHR key through `ferrohealth-secret` 0.2.3's `KeyWrap` with AES-256 key wrap with padding (RFC 5649), over the key id followed by the key, and `subject_key.wrap_algorithm` names `aes-256-kwp`. A wrapped key in the earlier AES-256-GCM form no longer unwraps, so a store made before this change is recreated, as every store before v0.1.0 is (#1070).
- `pgp` (rPGP) 0.22.1 and `ferrohealth-openpgp-pq` 0.2.0, which move together and are pinned exactly. Anchor, checkpoint, journal and fork record signatures made under rPGP 0.21 still verify, and signing is unchanged (#1071).
- `ferrotask-engine` and `ferrotask-tp` no longer link the OpenPGP and ML-DSA stack (`pgp`, `rsa`, `aws-lc-rs`): the keyring moves from `ferrotask_tp::trust` to `ferrotask_cds::trust`, and `ferrotask-tp` verifies a published definition's signatures through its `signature::SignatureCheck` port. A `ferrotask-tp` caller passes the keyring to `Library::validate` and `Library::load`, which replace `Library::trusting`; the server passes its one keyring to both loaders (#1121).
- Every time in a signed record and in the sink is RFC 3339 in UTC with six fractional digits, the form of a journal entry's `made_at`. This covers an anchor, a checkpoint, a restore epoch and its journal entry, a lost-instance record, a segment anchor entry and a sink segment record. A verifier and the sink reader refuse an integer time and any other spelling. A store or sink made before this change is recreated (#1132).

### Fixed

- Every control-plane journal entry names the time its change was made,
  `made_at`, by the database clock, as RFC 3339 in UTC with six fractional
  digits, inside the signed frame. A replay and the journal chain check
  refuse an entry without it, and `GET /ferrotask/operator/v1/operator_action`
  shows it on each action. A journal written before this release does not
  read and its store is recreated (#1049).
- `ferrotask verify` checks the sink's control-plane journal chain from the
  segment anchor that opens its oldest remaining segment, each entry under
  its role's journal certificate, and reports a segment missing out of
  order, a remaining chain with no covering anchor, an entry that does not
  verify or carries no time of its change, and a sink that lacks an entry
  the store marked published. The job now needs
  `[keys] journal_certificates_file` (#1058).
- A decision module's routes answer the CDS codes: a contest of an act
  contested already, or a review of a contest reviewed already, answers
  `409` with `B-STATE`, and a module deployment with no approval in force or
  held by a halt answers `409` with `B-NOT-DEPLOYABLE`. A work plan
  deployment keeps `P-NOT-DEPLOYABLE` (#1067).
- A `published` work plan or task definition loads only when one of its
  signatures verifies over its canonical form under a key the deployment
  trusts for the signer's namespace, as a decision module does. Each
  signature of one that does not is refused with the code of the first
  check it fails: `L-SIGNATURE-SIGNER` for a signer and key the deployment
  does not trust, `L-SIGNATURE-FORM` for a value that is no signature of its
  format, and `L-SIGNATURE` for a signature made over another digest, in the
  load, the dry run and `ferrotask artefact check` alike. A decision module's
  signatures are refused with the same three codes (#1080).
- The trusted signing keys are one section for decision modules and Task
  Planning definitions, `[[keys.artefact_trust]]`. A bootstrap file that
  still names `[[keys.module_trust]]` is refused at start; rename the
  section (#1080).
- A decision module load answers the CDS codes when what its checks run
  beside cannot be had: `502` with `B-CDR` when a template fetch from the
  CDR fails, and `503` with `B-UNAVAILABLE` when the store cannot be read (#1100).
- A work plan execution starts only through the live deployment of its definition. `POST /work_plan_execution` answers `P-NOT-DEPLOYABLE` (409) for a definition with no deployment or a withdrawn one, fills the parameters the body does not give from the deployment's values, and records the deployment version on the execution, whose history events take the deployment's data category. An execution that is already running continues after its deployment is withdrawn. A store created before this release is recreated, because `work_plan_execution` gains its deployment columns (#1109).
- Every deployment route (`POST /deployment`, `GET`, `PUT` and `DELETE /deployment/{deployment_id}` and its history) is authorised under the scope of the deployed definition's kind: `module-` for a decision module, `plan-` for a work plan. A decision module's deployment answers the CDS binding's `B-` codes for every refusal once its module is known, `B-STALE`, `B-IF-MATCH`, `B-FORBIDDEN` and `B-NOT-DEPLOYABLE` among them. A token holding only the `plan-` scope no longer reaches a module's deployment (#1110).
- Every operator API route accepts exactly the query parameters its OpenAPI document names and refuses any other, and a named-once parameter given twice, with `400` naming the parameter. `read_queues` and `get_execution` take none. Paging parameters are read percent-decoded, as every other query parameter is (#1112).
- Every REST API route, the callback endpoint included, accepts exactly the query parameters `openapi.json` names for it. It refuses any other, and a single-use parameter given twice, with `400` naming the parameter (`B-REQUEST` on the routes of the CDS binding). A route that documents no query parameter refuses any. The REST API and the operator API share one check, which runs before the route's handler (#1120).
- A CDS Hooks call or Feedback body that does not read is refused with the category and the place of the error. The refusal and its log line no longer quote a value from the body (#1127).
- A replacement through `POST /work_plan_execution` with `replaces` takes its parameter values as a creation does: the values the body gives, then those of the newer definition's deployment. A missing mandatory parameter, an undeclared one, an ill-typed one or one given twice answers `P-PARAMETER` (422), and the running execution stays as it was (#1151).
- `POST /deployment` and `PUT /deployment/{deployment_id}` check a work plan deployment's parameter values against the plan when the deployment is written. A parameter the plan doesn't declare, a value of the wrong type, a parameter stated without a value or stated twice answers `P-PARAMETER` (422), and nothing is written. Before this change such a value was refused only when an execution started (#1152).
- A commit point's history (each attempt and each operator decision) is now retained under the data category of the record that owns it, so it follows the same retention as the rest of that record. For a work plan execution that is the category of the deployment it was created through. For an unattended act it is the decision record's category. Before, every such row was retained under the fixed category `default` (#1153).
- A commit point's attempts and operator decisions are recorded in its
  history under the artefact kind that owns the point: `cds` for a decision
  record's unattended act, `tp` for a work plan execution (#1167).

### Security

Shipped with functional changes because: a VEX document describes the binary it ships with, so its corrections go out in the release they describe.

- The OpenVEX judgements of RUSTSEC-2023-0071 (`rsa`), RUSTSEC-2026-0387 (`crypto-bigint`) and RUSTSEC-2026-0620 (`curve25519-dalek`) in `security/vex/rust-advisories.openvex.json` describe each product as built: the `ferrotask` binary and image link all three through `pgp`, and are `not_affected` with `vulnerable_code_not_in_execute_path`, because no RSA, ECDSA, ECDH or Ed448 operation over a secret and no Edwards scalar multiplication runs through rPGP in them. `ferrotask-tp` and `ferrotask-engine` link none of the three (#1104, #1121).

## [0.0.5] - 2026-12-15

The REST API and the CDS binding. FerroTASK now serves the PROC 2.0.0 and CDS 3.0.0 drafts over an openEHR ITS-REST binding as a SMART App Launch resource server, and is a CDS Hooks 2.0.1 CDS Service. It adds the dispatch channel to external systems, event subscriptions, the runtime settings and approvals on the API, the access record lane, and the A2b re-evaluation of deployed modules. Its lanes rest until their work falls due, and the performance gate holds each change to the previous release's load.

### Added

- Each API client and each CDS client is held to the evaluations in flight
  the `limits` runtime setting allows it, read at each call so a lowered
  bound applies to the next evaluation. An evaluation over the bound, a
  `POST` to `/evaluation` or `/decision_trigger`,
  answers `503` with `Retry-After: 1` and the code `B-UNAVAILABLE`. The AQL change poll of every replica together keeps under
  the `cdr` setting's `poll_in_flight`, now at most 64: each query takes one
  of the deployment's slots, and a round that finds them all held waits for
  the next (#145).
- The CDS Hooks user mapping and FerroTASK's signed user assertion. An administrator proposes a mapping from a trusted CDS client's `iss` and `context.userId` to a CDR subject. It takes effect only when a second administrator, who is not the proposer, approves it, and one administrator retires it at once. Each step is a journal entry. A CDS Hooks user is acted for on the CDR by a `user-assertion+jwt` FerroTASK signs with its `[credentials.service_cdr]` ML-DSA-65 client key. The assertion carries the `cds_client` claim and lives for the `cdr` runtime setting's new `assertion_lifetime_seconds` (60 s by default, at most 300 s), and it is exchanged under RFC 8693 with no actor token. A missing or unmapped user, or an exchange the authorization server refuses, answers `403`, and an authorization server outage `503` with `Retry-After`. An approved or retired mapping drops the tokens held for the subject it named (#154).
- The controller's privacy officer records a data subject's contest of an
  A2b score under GDPR Art 22(3), with the statement sealed under the EHR's
  key on the decision record's history. Each contest waits on the reviewing
  role's worklist until the reviewer upholds it or records the superseding
  entry. Contests and outcomes survive a restore through the journal
  replay (#164).
- Every runtime settings proposal, approval, refusal and withdrawal, taken
  or refused, writes one access record through the access record lane,
  naming the person, their roles, the settings group, the proposal and the
  step and no setting value; a step whose record has no place is refused
  before it commits (#297).
- The dispatch channel to external systems. A system task's dispatch, and
  its cancellation, is posted to the endpoint the `systems` runtime setting
  gives its operation or organisation, as a `DISPATCH_REQUEST` or a
  `DISPATCH_CANCELLATION`, through the client a new `[[credentials.systems]]`
  entry configures with the family's endpoint table (origin `url`, TLS,
  OAuth 2.0 client credentials and retry). An endpoint outside that origin is
  refused. A cancellation that a timeout, an exit or the end of an execution
  records is owed on the dispatch and delivered by its own lane, retried
  until its system answers `2xx`, with the last failure recorded (#738).
- A deployed A2b module with a `score` output is evaluated again for an EHR
  on new inputs under the service identity: a change or poll that touches
  one of its data requirements, or a new task execution of the EHR, leaves a
  durable mark in the new `reevaluation` table, and each scheduler tick
  evaluates the marked modules, records each refusal code with the result
  and keeps the result as the subject's decision record. A score is held
  while an input was read absent, unknown or from a draft (`A-INPUTS`) (#744).
- The store applies `bulk_transition` and `bulk_assign` to a list of task
  executions, each under the row version its caller read, all or none. A
  list holding a task that commits to an EHR, a stale member, or a task
  named twice changes nothing, and the refusal names the member. The REST
  routes over them come with the worklist route group (#749).
- Choice groups are chosen at run time: a `condition` or `value` choice
  evaluates its guards over the values in its scope when it is reached and
  when a value it reads changes, a `performer` choice waits as `available`
  for `choose_branch`, and only the chosen branch's body is reached. A
  choice whose guards read patient-derived data is proposed unless the group's
  `confirmation` is `none`, and the store's `confirm_move` and `reject_move`
  apply or reject it. `choose_branch` chooses under the group's scope row
  version, and an override that `override` admits before the chosen body
  has started cancels the body reached for the overridden branch (#753).
- The REST API follows the HTTP rules of the drafts' chapters "REST
  binding (ITS)". A record answers a strong `ETag`, `"<uid>::<row
  version>"`; a change names it in `If-Match`, compared by RFC 9110's
  strong comparison, and is refused `400` without one and `412` with the
  current tag for a stale one. A lifecycle move is a `POST` of its event,
  answered `201` with the event's `Location` in the execution's history.
  `Prefer: return=minimal`, `identifier` or `representation` chooses the
  body of a creation, `Location` is sent only on `201`, lists take `offset`
  and `fetch`, and a `committer` in `openehr-audit-details` is refused.
  Every refusal carries its code of the `openehr_proc` or `openehr_cds`
  terminology, and the SMART guard places each path in the scope group of the class it
  addresses (#758).
- The REST API is a SMART App Launch 2.2.0 resource server through `ferrohealth-smart`. Every request under `/ferrotask/rest/openehr/v1` needs an access token of an `[auth.issuer.<name>]` authorization server, verified with ML-DSA alone unless `[auth] post_quantum_only = false`, and the SMART on openEHR scope its route needs; the user mapping, settings and halt routes also need the role the record names, read from the token's role claims through `[auth] administrator_claim` and the `roles` runtime setting at each request. A refusal carries ITS-REST's error body and the bearer challenge. A CDS client's JWT is checked against the client of the `cds_clients` runtime setting its `iss` names, which now takes a `jwks_uri`, and each `jti` is accepted once across replicas. `[auth] public_url` names FerroTASK's public base URL (#76).
- The approvals, A2b grants and artefact lifecycle on the REST API, as
  records about an artefact under its path. `POST
  /definition/{id}/approval` approves a draft artefact with the action
  classes the clinical approver confirms, `POST .../retirement` retires it
  and keeps it readable, and `GET .../approval` lists the rows. An
  `AUTOMATION_GRANT` posted to the same rows enables an A2b grant on a
  module for the `score` outputs it names, and a `GRANT_WITHDRAWAL` under
  `If-Match` withdraws one, each a row `grant-{n}`. `POST /definition` loads a decision module by
  every CDS 3.0.0 load check, a published one only under the deployment's
  `[[keys.module_trust]]` keys, `GET /definition` lists the artefacts,
  `GET /definition/{id}?view=load_report` reads the automation policy's report, and `PUT
  .../lifecycle_state` moves a definition or a module under `If-Match`. A
  refusal of the automation policy answers `P-POLICY` (#761).
- The runtime settings and the halts on the REST API. `GET /setting` and
  `GET /setting/{group}` read the groups, the settings version in the
  entity tag; `POST /change_request` naming the group, under `If-Match`
  applies an operational or safe change at once and makes any other a
  change request that `GET /change_request` lists, a second person
  decides with `POST /change_request/{id}/decision` and its proposer
  withdraws with `DELETE`. `POST /halt` sets the global halt or an
  artefact's, `DELETE /halt/{id}` releases it with its reason in
  `openehr-audit-details`, `GET /halt` lists what a halt held and `POST
  /held_commit/{commit_id}/decision` releases or discards it,
  and `GET` and `DELETE /halt/safe_mode` read and lift safe mode. Each needs
  its `admin-` scope and the role of its group (#762).
- The REST API's execution, task, group, proposal, hold, worklist and
  change set routes on the ITS-REST binding under
  `/ferrotask/rest/openehr/v1`. A work plan execution takes every status
  move of the draft's table as a `POST` of `UPDATE_EXECUTION_STATUS`
  (`activate`, `suspend_execution`, `resume_execution`, `cancel_execution`,
  `abandon_execution`, `mark_execution_in_error` for a caller with the
  record corrector role), a `PUT` that changes `based_on`, `encounter` and
  `timeline_origin`, a replacement by `POST` with `replaces` under
  `If-Match` on the old execution, and a notification. A task execution
  takes an allocation, a retry by `POST /task_execution` with `retry_of`,
  and a `PATCH` of its priority or business status, a `null` priority
  clearing a clinician's pin. A group execution is read and takes a
  discretionary item; a choice group takes `branch_choice`; a proposal is
  read and decided; a hold is read and acknowledged, with an optional
  comment. `GET /work_plan_execution` is the one execution search, with
  the filter's members and `ehr_id` as parameters, answering
  `list_executions` or, with `view=population`, `query_population`;
  `query_worklist` takes `GET` with parameters and `POST` of the filter,
  each with `offset` and `fetch`; `read_history` takes `from_sequence`,
  `to_sequence` and `segment`, and a task plan execution is read by uid. `POST /change_set` applies
  `create_execution` for several subjects, `bulk_transition` and
  `bulk_assign` all or none and keeps the set at `/change_set/{uid}`, each
  member sealed under its execution's subject key and removed by an
  erasure. Each refusal carries the draft's code (`P-REQUIRED`,
  `P-OWNER`, `P-NOT-OPEN`, `P-MAX`, `P-RETRY`, `P-CONCEPT`, `P-CAUSE`,
  `P-DECIDER`, `P-FROM`, `P-RIGHT`, `P-PERFORMER`, `P-COORDINATION`,
  `P-OFFERED` and the rest) (#763).
- The CDS binding gains these routes: (#764)
  - `POST /evaluation` evaluates a deployed module for the EHR its request names, under the caller's CDR access. It answers `201` with the result's `Location`, or `422` with the request's `R-` code.
  - `GET /evaluation/{uid}` reads a result, and answers `404` with `R-RESULT-UNKNOWN` for an unknown or unreadable result.
  - `GET /definition/{module_id}?view=data_requirement` returns each compiled query and its window at an instant.
  - `GET /unattended_act?ehr_id=` and `GET /unattended_act/{uid}` read an EHR's unattended acts.
  - `POST /unattended_act/{uid}/contest` lets a privacy officer contest an act. `POST …/contest/{cid}/review` gives a reviewer's outcome under `If-Match`.
- User mappings are the settings group `user_mapping`, listed at `GET /setting/user_mapping` and proposed at `POST /change_request`. A second administrator approves a proposal through `/change_request/{uid}`, beside the settings' change requests (#764).
- Every evaluation result's `uid` is a UUIDv7 (#764).
- The decision service of the CDS binding: `POST /decision_trigger`
  evaluates, for the EHR `openehr-ehr-id` names, every deployment whose `TRIGGER_BINDING` matches a
  `DECISION_TRIGGER` and answers a `DECISION_TRIGGER_RESULT`,
  `GET /deployment` lists one `DECISION_SERVICE_DESCRIPTOR` per
  deployment that binds a trigger, and
  `POST /decision_record/{uid}/feedback` records a `CARD_FEEDBACK` on
  the result, refusing a card the result did not emit with `B-CARD`. An
  `EVALUATION_REQUEST` carries the compositions being edited in
  `context.draft_compositions`, canonical or FLAT under
  `openehr-template-id`: each joins the retrieve in place of the version it
  edits, its rows name it by `INPUT_RECORD.draft_index`, a draft of another
  EHR or not valid against its template is refused with `R-DRAFT`, and a
  result that read one is no basis of an unattended act (`A-INPUTS`). The
  request's `requested_by` is the caller. A deployment of a decision module
  names its `triggers` and its card `language` in its settings in place of
  `hooks` (#765).
- The engine and store paths of the PROC 2.0.0 draft's `suspend_execution`,
  `resume_execution`, `mark_execution_in_error`, `notify`,
  `set_business_status`, `set_priority` and `acknowledge_hold`, of
  `create_execution` for several subjects at once, and of `retry` and
  `add_discretionary_item` under the row version their caller read, with a
  discretionary item's `applicability` evaluated. No timer of a suspended
  execution fires and no task of it is enabled until it resumes. The `roles`
  runtime setting names the `assigner` and `record_corrector` claims, the
  draft's rights to assign and reassign tasks and to correct records (#769).
- The REST API, an openEHR ITS-REST binding of the PROC 2.0.0 and CDS
  3.0.0 drafts under `/ferrotask/rest/openehr/v1` (each draft's chapter
  "REST binding (ITS)"), described by its OpenAPI 3.1 document
  (`app/ferrotask-server/openapi.json`), which a test holds equal to the
  routes the router serves. `POST /definition` loads a PROC 2.0.0
  definition checked against the draft's definition rules, with each ADL
  1.4 template it names fetched from the CDR, its dry run `POST
  /definition?dry_run=true` answers its `VALIDATION_REPORT` and `GET /definition/{definition_id}`
  reads one by its complete identifier. `POST /deployment` deploys an
  approved work plan with its stored queries, `PUT
  /deployment/{deployment_id}` writes its next version under `If-Match`, and
  `GET` reads the latest. `POST /work_plan_execution` creates an execution
  for the EHR `openehr-ehr-id` names, or for the group subject its body
  names, `POST /work_plan_execution/{uid}/status` with
  `{"to_status": "active"}` activates it, and `GET /work_plan_execution/{uid}`,
  `.../history` and `.../history/{sequence}` read it. `GET
  /task_execution/{uid}` reads a task and `POST
  /task_execution/{uid}/transition` moves it with an `UPDATE_TASK_TRANSITION`.
  A record of a patient whose EHR the caller does not read answers `404` (#77).
- A present A2b `score` output of a re-evaluation is committed unattended
  under the service identity. It is committed only when every run-time
  check passes: the grant, the halts, both ceilings, the switch, the CDR's
  declaration, its value and every input read present. FerroTASK writes the
  value into the node its `OUTPUT_TARGET` names. The commit point is keyed
  to the decision record, with the module in `guideline_id`, and it
  re-checks the composition's entries by action class and RM class. Once
  the CDR holds the composition, the decision record carries the act's
  `UNATTENDED_ACT_RECORD` naming the committed version. A value that fails a
  check is recorded with the result as its refusal code. The `locale`
  setting gains `territory`, which the composition names (#772).
- An event choice group (`CHOICE_GROUP` of `choice_kind` `event`, PROC
  2.0.0 draft) arms each branch's event in that branch's scope when it is
  reached: a timer event as a timer, a notification or item event as the
  item's other events wait. The first event to occur chooses its branch,
  and choosing leaves the other branches' scopes, which disarms their
  events (#774).
- A running execution evaluates each task's `start.preconditions`, each
  `EXIT_SPEC.condition` and each `STATE_TRIGGER` among the start and exit
  events, when the item is reached and whenever a variable a condition reads
  changes (PROC 2.0.0 draft, "Availability", `EXIT_SPEC`, `STATE_TRIGGER`).
  Only `True` satisfies a condition. A false or unknown precondition keeps
  the task `planned`, and one over data that is not recorded raises a
  `data_absent` proposal. A `becomes_true` trigger occurs only when its
  condition changes to `True`. An enable, an exit or a trigger derived from
  patient data with `confirmation` `required` is proposed. `confirm_move`
  applies the proposal as the person's act and `reject_move` leaves it, and
  a proposal whose basis is gone or whose target ended is withdrawn (#775).
- The store keeps an artefact's approval, its A2b grants and their
  withdrawal, and a Task Planning definition's lifecycle move, each one
  transaction with its signed journal entry that the journal replay applies
  again. An approval covers the OPTs the upload compiled against and
  refuses the uploader; a withdrawn grant no longer acts, and every A2b
  priority set under it reverts with the cause `withdrawal`. A
  definition's decision calls resolve against the stored decision modules (#778).
- FerroTASK is a CDS Hooks 2.0.1 CDS Service. `GET /cds-services` lists one service per hook a deployment of an approved decision module binds, and `POST /cds-services/{id}` answers a hook call with the module's cards. A deployment of a decision module states its hooks, each with a service id, title and description, its parameter values and the data category of its decision records. The client's JWT is checked first, its algorithms narrowed per client by the `cds_clients` setting's new `algorithms` list. The call's user is acted for on the CDR under the exchanged token, and `context.patientId` is resolved in the `cdr` setting's `subject_namespace`. Each card is rendered by the CDS 3.0.0 draft's table in the client's language, then the `locale` default, then the module's original language. Its detail placeholders are rendered and its Markdown escaped, and it carries no `systemActions` and no suggestion actions. The result is kept as the sealed decision record of its `uid`, with every card and suggestion UUID the call issued, the client's `iss`, the hook instance and the mapped user. Every CDR call's access record names the CDS client and the hook instance. A call answers `200` only for a completed evaluation. It answers `503` with `Retry-After` for an outage, `503` with none for a halt, `401` for a client JWT check, `403` for a user who cannot be acted for or a CDR that refuses the exchanged token, and `500` otherwise (#78).
- `[[keys.module_trust]]` names each key a `published` decision module's signature verifies under, by signer namespace, as `artefact check --trust` does (#78).
- The `ferrotask-cds-hooks` crate holds the CDS Hooks 2.0.1 discovery, request, response, card and feedback types, with the hook context's FHIR R4 resources as `fhir-types` resources (#78).
- Event subscriptions on the REST API (PROC 2.0.0 draft, `subscribe`).
  `POST /subscription` takes a `SUBSCRIPTION` with its filter and `https`
  endpoint, `GET /subscription/{uid}` reads it, and `DELETE` ends it
  under `If-Match` and keeps it. A subscription needs
  `admin-subscription` and the subscriber's `execution-` read scope for
  every definition its filter can match. Each matching event recorded
  after the subscription is made reaches the endpoint as one
  `EVENT_DELIVERY` per execution, in sequence order, retried until a
  `2xx` answer. The new `[credentials.outbound] trust_roots_file` names
  the roots the endpoint's certificate is verified against; without it
  no subscription is taken (#788).
- CDS Hooks Feedback at `POST /cds-services/{id}/feedback`. An item is recorded only for a card FerroTASK issued to the calling client through that service, naming only suggestions the card carried; any other item is refused and logged, and the call answers `400` naming how many were refused. A recorded item joins the card's decision record, sealed into its chain with the user's comment. Each action of an accepted suggestion is offered once on the worklist of the clinician the card was issued to, and a repeated acceptance offers nothing twice. Feedback commits nothing and activates nothing. The acceptance and override rates per artefact count each card once per outcome (#79).
- `query_worklist` of the PROC 2.0.0 draft under the caller's own access
  (`ferrotask_server::worklist`): every execution with an open task is located
  before a record opens, the CDR is asked under the caller's token whether it
  reads each EHR, once per EHR per query with 8 probes in flight, and only
  those records are opened, so a hidden task changes no count,
  page or order. Tasks are offered by ownership or by a `PERFORMER_SPEC` role
  the caller holds through the new `performers` list of the `roles` runtime
  setting, held to the `WORKLIST_FILTER` and ordered by priority, due time,
  available time and uid (rule W1). A pending proposal resting on patient data
  is offered only once its basis reads the same under the caller's token (#80).
- A claim on a task still `available` lapses after the `claim_lapse_minutes`
  of the new `worklist` runtime setting (480 by default): a timer in the task's
  scope clears the owner, recorded as `released` with `source` `system` (#80).
- `ferrotask-bench probe` measures the worklist's access probe against the
  seeded reference CDR (#80).
- Every refusal of the REST API and the CDS Service names the server's
  request id as its problem's `instance`, a `urn:uuid:` URI, as the stack's
  own refusals do, through `ferrohealth-server` 0.16.6. The per-client
  evaluation bound counts its evaluations through that crate's
  `caller_concurrency`, with the bounds still read from the `limits`
  setting at each call (#808).
- `GET /decision_record/{uid}` explains one decision record by
  reference under the caller's access (GDPR Art 15(1)(h) and Art 22). It
  answers the module and its digest, the engine, the instant, each input by
  composition version, entry position and digest, each requirement's state
  and exclusions counted by reason, the rule and table outcomes, the outputs
  by name and state, and the actions and cards, with no value. A record of
  an EHR the caller does not read answers `404` (`B-NOT-FOUND`), and an id
  from a restore's lost window answers `410` (`B-LOST-IN-RESTORE`) with the
  restore point (#81).
- An external scheduling system reports an appointment to an execution
  through `POST /work_plan_execution/{uid}/notification` with the kind
  `appointment_set`, `appointment_moved` or `appointment_cancelled` and an
  `appointment` member (its `OBJECT_REF`, `start` and `end`). The
  `APPOINTMENT_EVENT`s that name the appointment arm at its point, move with
  it and are disarmed when it is cancelled. A timer already claimed or fired
  is left as it is, and an item reached later arms at the reported point (#815).
- The access record lane: every access to patient data through FerroTASK,
  attended or unattended, writes one Regulation (EU) 2025/327 Annex II 3.2
  access record through `ehds-logging`, sent as an IHE BALP `AuditEvent` to
  the deployment's audit record repository over the ITI-20 ATX: FHIR Feed
  through `ihe-atna`. The new `[audit]` bootstrap section names the
  repository, the spool and the category map. Each CDR call that reaches
  patient data, each halt, release and lift of safe mode, and each erasure
  run and decision is recorded; an access whose record has no place in the
  spool is refused before it reaches the CDR, and a CDR identity is
  refused without `[audit]` (#82).
- `POST /callback_notification` takes a `CALLBACK_NOTIFICATION` from a configured
  system or organisation, authenticated by its OAuth 2.0 client, matches it to
  its task execution by `correlation_id` alone (PROC 2.0.0 draft, rule E11)
  and accepts it only from the system or organisation the dispatch went to;
  any other callback gets the same `404` and is recorded nowhere. A callback
  moves the task as the draft's table gives, joins its entries to
  `reported_entries`, and with `completed` may carry a system task's output,
  which becomes the task's commit point in the same transaction. Each
  dispatch is recorded with its correlation id and its target, and closes
  when its task ends by any move (#83).
- The dispatch lane. Each `SYSTEM_REQUEST_TASK` that becomes `available` is
  marked by the store, and the engine dispatches a `logistics` operation that
  no patient data starts by itself, under the service identity, with its
  `input_map` evaluated over the execution's context values and sent as the
  `DISPATCH_REQUEST`'s `arguments`. An operation the `systems` setting no
  longer declares, or whose class or signature differs from what the approval
  confirmed, holds the task `available` with the refusal on its mark until
  the settings change. An approval records the signature of each operation it
  confirms (#850).
- An external request is dispatched inside its performer's request. A
  performer's `commence` of a blocking `EXTERNAL_REQUEST_TASK`, or `complete`
  of a non-blocking one, posts its `DISPATCH_REQUEST` to the recipient
  organisation's endpoint under that organisation's `[[credentials.systems]]`
  client and records the move as the performer's. An organisation the
  `systems` setting no longer configures holds the task with `P-STATE`, and a
  post that fails fails the task and answers `P-UNAVAILABLE` with the
  upstream status (#851).
- A system request's completing callback may carry `outputs`, its outputs by
  name, which the call's `output_map` binds to its context variables; an
  output the operation does not declare, or one its variable cannot hold, is
  refused with `P-PARAMETER` (#851).
- The store rebuilds every record of a work plan execution, its proposals
  and holds among them, from the history at any sequence number through one
  engine fold (`ferrotask_store::rebuild::rebuilt`,
  `ferrotask_engine::history::read::Rebuilt`), opening the rows sealed under
  a patient's key and passing over those an erasure shredded. The TP
  conformance corpus now checks rule H1 after every step of four scripted
  runs (#852).
- The re-read lane and the worklist's re-check read a watched variable
  whose `QUERY_CALL` maps inputs. The engine evaluates the call's
  `input_map` over the values the variable's scope reads, through the same
  evaluation a system call's arguments take, and binds each value as the
  query's parameter. Before this, such a variable was refused and its
  re-reads stayed pending (#868).
- A system request task whose arguments read a patient-derived variable is a `dispatch` proposal with its evaluated arguments frozen, and `confirm_move` sends exactly those arguments as the confirming person's move (PROC 2.0.0 draft, rule E30) (#905).
- Every proposal records in `results` the uid of each `EVALUATION_RESULT` its basis variables were set from, read from the `result_variable` of the decision call that binds them (PROC 2.0.0 draft, `PROPOSAL`). A choice proposal's `basis` names the variables its guards read (#962).
- A clinical approver grants a work plan definition's patient-derived task
  priorities through its approval rows: a `POST` of an `AUTOMATION_GRANT`
  to `/definition/{id}/approval` naming `tasks` in place of `outputs`
  covers the action `priority` on each task whose priority reads a
  patient-derived variable. With the `[automation] unattended_clinical`
  switch on, such a priority then applies with the grant recorded as its
  event's `authorisation`, where it was a proposal before. A task whose
  priority is a constant, a workflow fact or a library expression is
  refused with `P-POLICY`, and a grant on a plan that names outputs with
  `P-REQUEST`. A grant row now shows its `tasks` (#964).

### Changed

- The commit, recovery, dispatch and subscription delivery lanes of `ferrotask serve` no longer run a transaction every 2 seconds at rest. Each sleeps until its next work falls due, at most a minute, and the store wakes it through its own channel (`ferrotask_commit`, `ferrotask_recovery`, `ferrotask_dispatch`, `ferrotask_delivery`) when a row change gives it work, so the server at rest with every lane running stays under 5 transactions a second (#1000).
- `ferrotask serve` at rest runs about 3 transactions a second against the store instead of about 9. The scheduler sleeps until its next due instant, read in one statement, and the store wakes it through the `ferrotask_due` channel when a row change gives it new work. The settings follow by notification alone, and the journal check reads in one transaction (#1000).
- The request id FerroTASK sends with each CDR call is a version 7 UUID, and
  creating an execution or a change set answers `503` when the operating
  system's random source fails, where the request failed with a panic (#1002).
- FerroTASK builds with Rust 1.100.1 and declares Rust 1.99 as its minimum
  supported version; it was 1.98. `ferrotask config check` exits with the
  code the shared configuration check returns (#1003).
- FerroTASK builds on `ferrohealth-smart` 0.44.0, which shares
  `ferrohealth-server` 0.17 with it, so the build holds one copy of the
  server crate (#1012).
- The workspace moves to the `openehr-*` crates 0.18.0 (#1020).
- The journal publisher runs on each outbox entry any replica or job
  writes, by a database notification, where it ran every 2 seconds; a
  failed pass is tried again after the `journal` setting's
  `publish_interval`, and a pass runs once a minute at rest. A server at
  rest runs fewer PostgreSQL transactions (#1025).
- The scheduler ticks again at once while a re-read or re-evaluation drain
  takes a full batch, where it waited 2 seconds between batches, so the
  marks a start finds drain in one burst (#1025).
- A CDS Hooks call is the decision service's evaluation of a trigger of kind
  `cds_hook`, its `hookInstance` the request id, and CDS Hooks discovery lists
  one service per `TRIGGER_BINDING` of that kind, titled by the module's
  concept and described by its purpose in the deployment's language (#766).
- A decision module's title is the `title` entry of its description's
  `other_details` in the rendering language, which `GET /deployment`
  and CDS Hooks discovery list, and the concept of its identifier when it
  carries none. The CDS 3.0.0 draft gives `DEPLOYMENT` a `data_category`, an
  EHDS Art 14(1) category, and `CARD_FEEDBACK` a `comment` (#766).
- The REST API takes SMART on openEHR scopes in place of the
  `__ferrotask.<group>.read` and `.write` pairs. Each route needs a scope
  `<compartment>/<family>-<id>.<permissions>` of the drafts' families
  `plan-`, `execution-`, `task-`, `module-`, `evaluation-` and `admin-`,
  whose id pattern is matched against the definition or module the route
  names or the record it touches, so `user/task-org.example::*.u` moves only
  the tasks of `org.example` definitions. A `patient/` scope counts only for
  the issuer `[credentials.onward]` exchanges at the CDR, and then only on a
  record of its `ehrId`; a bare `system/execution-*` or `system/task-*`
  counts only for a client the `systems` setting names. A token without the
  scope a record needs answers `403` (`P-FORBIDDEN` or `B-FORBIDDEN`).
  `ferrohealth-smart` moves to 0.43.0 with its `openehr` feature (#767).
- Every refusal of the REST API, the SMART guard, the evaluation limits,
  the token exchange and the callback endpoint is RFC 9457 problem details
  (`application/problem+json`), as FerroEHR answers. The `type` is one of
  FerroTASK's problem types under `https://ferrotask.eu/problems/`, chosen
  by the status; the extension member `codes` names each `openehr_proc` or
  `openehr_cds` code, `violations` each rule and JSON pointer, and a CDR
  failure adds `upstream_status`, `refusal_class` and `cdr_request_id` (#800).
- `[credentials.privacy_cdr]` and `[credentials.service_cdr]` are now two
  FerroHEALTH family tables each: `oauth`, `ferrohealth-smart`'s client
  credentials table (`issuer` or `token_endpoint`, `client_id`,
  `client_auth = "private_key_jwt"`, `private_key_file`, `kid`), and `tls`,
  the family's outbound TLS table (`trust_roots_file`,
  `client_identity_file` with the certificate chain and key in one PEM).
  `assertion_key_file`, `assertion_key_id`, `cdr_trust_roots_file`,
  `client_certificate_file` and `client_key_file` are removed. FerroTASK
  still refuses a classical assertion key, a client secret, a scope, a
  hand-set `certificate_bound` and a TLS minimum below 1.3 (#806).
- A work plan definition is parsed once per content hash per process: the
  store and the routes read an execution's definition through one cache, and
  read its canonical bytes only the first time they meet its hash (#811).
- A task transition, a timer firing and every other store operation read the
  execution's records once per transaction and keep them as each step writes,
  so a transition runs the same number of SQL statements whatever the number
  of tasks in its execution: a `commence` at 64 tasks drops from 438
  statements to 24, and from 68 ms to 3 ms at p50 on the local bench (#811).
- Ending, suspending, resuming and correcting an execution, and re-deriving
  its timers at start, read the execution through the same unit of work as a
  transition, and the execution's state reads before activation, when it has
  no timeline yet. A transition runs one statement fewer (#811).
- `query_worklist` reads sets: the keys of the tasks the caller sees by role
  or ownership in one statement, the subject keys in one, and the filter,
  the draft's order, the count and the page in one, opening only the page's
  records and re-checking only the page's proposals. A call runs the same
  statements whatever the number of executions; at 2,160 executions it
  drops from 21,602 statements to a handful. Each task execution's row
  keeps the columns the worklist reads, among them an HMAC of its owner
  under a key derived from the key-encryption key, and an index on the
  task state serves the read (#812).
- `serve`'s scheduler starts the next tick at once while a tick stops at
  its limit of 256 timers, and waits for the next 2-second tick only once
  the due timers and holds are drained. A timer's effect makes no CDR call
  while its claim's transaction is open: a call it has no answer for
  defers the timer, the scheduler makes the call after the commit and
  claims the timer again. The subject keys of a batch open in one
  statement (#813).
- A write route finds the event its operation recorded among the history rows
  after the operation's start, read by sequence and event kind in SQL, and
  `read_history`, a history segment and one event read only the rows they
  answer with, paged in SQL, so none of them reads and unseals the whole
  history of a long-running execution (#816).
- A write route answers with the `Location` of the event its own store
  operation recorded, which the operation returns, instead of reading the
  history before and after it (#816).
- The commit lane claims its points by lease in a short transaction, calls
  the CDR with no transaction open and records each outcome in a
  transaction that holds the lease, attempting up to the `cdr` setting's new
  `commit_in_flight` (8 by default, at most 64) points side by side per
  replica. A replica that dies mid-call leaves its points to the next claim
  once the two-minute lease ends; exactly-once still rests on the commit
  key the CDR is asked for before every write (#817).
- The REST API reads `CREATE_WORK_PLAN_EXECUTION`, `PARAMETER_VALUE`,
  `UPDATE_EXECUTION_STATUS`, `UPDATE_NOTIFICATION`, `UPDATE_BRANCH_CHOICE`,
  `UPDATE_PROPOSAL_DECISION` and `CHANGE_SET` with its members through the
  classes `openehr-proc` 0.15.0 generates from the PROC 2.0.0 draft, and
  answers `EXECUTION_TREE` and `WORKLIST_RESULT` through them. Each body may
  carry its `_type`. A change set with no member is refused `400` with
  `P-REQUEST`, since the class reads a non-empty list, and one naming its
  `uid`, `actor`, `time` or a member's `result` is refused `422`. A
  replacement takes no coded reason, as the draft gives it none (#825).
- The listings of the REST binding page in SQL: approvals, grants, held
  commit points and definitions read only the rows of their page. A listing
  without `fetch` answers at most 50 rows, as the OpenAPI document states;
  the executions and the population keep their page after the caller's CDR
  has decided which rows the caller reads (#826).
- The object-lock journal sink reaches its object store through the
  family's outbound TLS table, `[journal.sink.tls]` (`trust_roots_file`,
  `trust_roots_without_revocation_file`, `client_identity_file`), built by
  `ferrohealth-smart`'s `ServerTls` over the family provider: TLS 1.3 with
  X25519MLKEM768 first, the platform's roots beside the table's, and the
  endpoint's chain checked for revocation before the first publish.
  `[journal.sink] ca_file` is removed, and a TLS minimum below 1.3 is
  refused (#828).
- The `systems` runtime setting is an object of `services` and
  `organisations`. A service names the OAuth 2.0 `client_id` its callbacks
  come from and every operation FerroTASK may call on it, each with its
  `endpoint`, its signature and exactly one action class of section 10.1
  (`worklist_priority` excepted); an organisation an `EXTERNAL_REQUEST_TASK`
  posts to is keyed by its `PARTY_REF` namespace and id, with its `endpoint`
  and `client_id`. The settings validation refuses an operation with no class
  or another class, a URL that is not `https`, and a `client_id` two senders
  share. The old list of systems with one endpoint each is refused (#83).
- `POST /task_execution/{uid}/transition` reads the generated
  `UPDATE_TASK_TRANSITION`: its `composition` is a canonical `COMPOSITION`,
  with `_type`, or a FLAT document of the template `openehr-template-id`
  names, either checked against the task's template before the commit.
  `POST .../allocation` reads the generated `UPDATE_ALLOCATION`: an
  assignment states the new owner's roles in `owner_roles`, which replaces
  `roles`, is matched against the task's `PERFORMER_SPEC` and is recorded
  in the `ALLOCATION_EVENT` (#873).
- Breaking: a definition's load report and a module's data requirements are
  views of the definition, `GET /definition/{id}?view=load_report` and
  `?view=data_requirement&instant=…&time_zone=…`, and `GET /halt` lists the
  held commit points with the halts. `/definition/{id}/load_report`,
  `/definition/{id}/data_requirement` and `GET /held_commit` are gone (#880).
- Breaking: the decision service's discovery is `GET /deployment`, one
  `DECISION_SERVICE_DESCRIPTOR` per deployment that binds a trigger;
  `GET /decision_service` is gone (#880).
- Breaking: every resource of the REST API has one address, and no path
  carries `/ehr/{ehr_id}`. A record names its patient in its own `ehr_id`,
  a list takes `?ehr_id=`, and a `patient/` token reads only its launch
  EHR's records, by address or by list. `POST /work_plan_execution` creates
  an individual subject's execution for the EHR `openehr-ehr-id` names;
  `GET /work_plan_execution` is the one execution search, answering
  `query_population` under `view=population`; a task's priority and
  business status change by a `PATCH` of the task execution; a history
  segment is read through `read_history`'s `segment`; a deployment's
  versions are at `/deployment/{id}/history`; card feedback is posted to
  `/decision_record/{uid}/feedback`; and safe mode is the halt
  `/halt/safe_mode`. An evaluation or a trigger for an EHR the caller does
  not read answers `404` with `B-NOT-FOUND` (#880).
- Breaking: every change to a settings group or a user mapping is proposed
  at `POST /change_request` with `{"group": …, "value": …}`. The user
  mappings are the settings group `user_mapping`, read at `GET
  /setting/user_mapping`; `/setting/{group}/change_request`, `/user_mapping`
  and `/user_mapping/change_request` are gone (#880).
- Breaking: work plan and task definitions and decision modules share one
  tree, `/definition/{definition_id}`. `POST /definition` loads either, its
  kind read from the content's `_type`; `GET /definition` lists both; and
  one set of read, load report, approval, retirement and lifecycle routes
  serves both, each checked in the `plan-` or `module-` family by the
  artefact's kind. One identifier holds one artefact of either kind. A
  module's lifecycle state moves as a definition's does (#880).
- Breaking: `validate_definition` is the dry run of the load, `POST
  /definition?dry_run=true`, which answers the `VALIDATION_REPORT` and
  stores nothing; `POST /definition/validation` is gone (#880).
- Execution records kept in the clear are stored as `json` instead of
  `jsonb`, so they read back in the order they were written and decode
  straight to their type, without first being read into a JSON tree. With
  fewer copies on the way, activating 64 parallel tasks makes 33,993
  allocations instead of 50,453, and a commence plus a finish of one of
  them 3,041 instead of 4,336. An HTTP transition answers from the task it
  wrote, running 27 statements instead of 31. A canonical composition is
  committed without being copied, and settings and journal entries are
  written without a string round trip (#881).
- A worklist page's offerings share their work plan definition and task
  definitions instead of copying them: a page of 20 tasks of a 64-task
  plan makes 1,086 allocations instead of 1,754 (1,885 before execution
  records were stored as `json`) (#881).
- The two specification drafts under `docs/drafts/` take the licences of the openEHR specifications: CC BY-ND 3.0 for the text and CC BY-SA 3.0 for the schemas and examples, so the openEHR community can adopt them; the rest of FerroTASK stays under BUSL-1.1 (#882).
- A task transition through the REST API reads the task and the state of
  its execution once: the store's unit starts from the route's read, so a
  `commence` at 16 or at 64 tasks runs 31 statements in place of 37, held
  by the `http_transition` count gate (#885).
- Activating an execution and moving its tasks no longer copy the work plan
  or the execution's records to walk or scan them, and a write in a
  transaction no longer copies the records it leaves alone: activating 64
  parallel tasks makes 42,708 allocations instead of 148,018, and a task
  transition in such an execution about 1,900 instead of 4,900 (#886).
- Task Planning definitions a work plan refines are parsed once per content
  per process, as work plans are, and both are found by the artefact's
  content hash, so a state read fetches a definition's canonical bytes only
  the first time: a task transition at 64 tasks allocates 803 KB instead of
  945 KB. The store now refuses an artefact whose content hash is not the
  SHA-256 of its canonical bytes (`artefact_content_hash`) (#887).
- `read_history` answers each event with the JSON its history row stores,
  with no decode and no re-encode, and an opened event's plaintext stays in
  its zeroizing buffer until it is written. A task's transition through
  the REST API reads the task once per request, and the groups a task's
  patient is resolved through are read with no task row decoded (#888).
- An evaluation makes about a fifth fewer allocations: a request with no
  FLAT composition is read once straight to its typed form, the entries of
  a retrieved composition are moved out of its JSON instead of copied, a
  quantity or a reference is read from its JSON without a copy, and the
  duration steps of a difference are built without writing and reading
  text. `ferrotask-bench evaluation` reports the allocations, bytes and time
  of one evaluation of each example module (#889).
- The timers of one claimed batch read each execution's state once: a
  timer starts from the state an earlier timer of its batch left, and a
  rolled-back timer forgets it. A batch of eight timeouts on one execution
  runs 251 statements instead of 279 (#890).
- The commit lane sends each composition to the CDR as the canonical JSON
  its commit point stores, with no decode, clone or re-encode, on the
  `openehr-*` crates 0.19.0, whose `contribution_create` takes pre-encoded
  version data. An attempt on a 1.4 KB composition makes 25 allocations
  instead of 83 (#891).
- Sealing and opening a record build its additional data on the stack:
  a seal now makes 2 allocations instead of 4 and an open 1 instead of 3.
  The additional data's bytes are unchanged, so every stored record still
  opens (#893).
- The CDS 3.0.0 draft is a core a community can adopt, an optional REST binding and FerroHEALTH's governance profile (`docs/governance/ferrohealth_governance_profile.adoc`), which now holds grants, deployments, contests and the product codes; the draft gains a compiled time predicate, a `record` flag with a decision record that names its result, the trigger as an evaluation request, and approvals of a published module's digest, and loses the `worklist_priority` act (#895).
- Decision modules are read on the restructured CDS 3.0.0 draft model of
  `openehr-cds` 0.17.0: the lifecycle state is the description's
  `lifecycle_state`, one of the five states, and a `published` module
  carries an approval of its own digest beside its signature; the intended
  use sits on the module, module pins are artefact pins of kind `module`,
  an output's target is `target_template_id` and `target_path`, and the
  values of inputs, parameters and outputs are canonical JSON. A module's
  tests are its `test_cases`, each naming the outputs an authorisation
  covers in `authorised_outputs` (#896).
- The evaluation service keeps a result only when its request sets `record`,
  when it emits a card or an action, or when an output of it is committed or
  proposed without a person, and `POST /evaluation` answers any other result
  `200` with no `Location` (CDS 3.0.0 draft master10, "Kept results and
  decision records"). A plan's decision call with a `result_variable` sets
  `record` (#897).
- `GET /decision_record/{uid}` answers the result's `DECISION_RECORD`: its
  result, subject and module, the card feedback by either transport and its
  unattended acts. The value-free explanation is
  `GET /evaluation/{uid}?view=explanation`, the result without its
  parameters, supplied inputs, output values and anchor times (#897).
- A CDS Hooks feedback item is recorded as the `CARD_FEEDBACK` it reads as,
  so a decision record holds the feedback of both transports in one form (#897).
- A data requirement with a window or a currency compiles the CDS draft's
  time predicate into its stored query, on the anchor's text and below
  `CONTAINS EVENT v` for rows per event, and each evaluation fills its two
  literals at the evaluation's instant. The CDR returns only the
  compositions whose anchor can lie in the window and is not stale, so a
  subject with a reading every 15 minutes, its time constrained to a full
  date by the template, is no longer read in full for a six-hour window (#898).
- The Task Planning 2.0.0 draft is a core, an optional REST binding and the FerroHEALTH governance profile; its history records every change of a record as a partial record in one generic event, with verb events only for transitions, allocations, dispatches and decisions; a task's priority is the plan's own expression; a published definition carries an approval of its digest; and an author writes far less, with defaults for every obvious member and an authoring guide (#901).
- The Task Planning loader reads the restructured PROC 2.0.0 draft model.
  It derives which variables are patient-derived, refuses `null` and `[]`
  in a definition, and holds rule D9: a `published` definition loads only
  with the digest of its canonical form, a signature and an approval, and a
  definition in `rejected` does not load. A definition is stored as its
  canonical form with its `authentication` beside it, and
  `create_execution` refuses a published definition with no approval of its
  digest with `P-NOT-APPROVED`. The RFC 8785 canonical form and its digests
  move from `ferrotask-cds` to `ferrotask_tp::canonical`, which both
  artefact kinds read (#902).
- A task's priority is the plan's own expression: `TASK.priority`, else its
  task definition's, an expression of type `Terminology_code` that the
  engine evaluates when the task is created and again whenever a variable it
  reads changes. A value that reads a patient-derived variable applies
  without a person only under a grant on the work plan definition that names
  the task, with the A2b switch on, and the event names the grant as its
  `authorisation`; otherwise it is a `PROPOSAL` of kind `priority`. A
  priority set with `PATCH /task_execution/{uid}` is pinned, and a `null`
  priority clears the pin so the expression applies again (#904).
- A dispatch the engine does not send keeps its task `available` with a coded reason in `dispatch_refusal`, shown on the worklist entry. A call of a class other than `logistics` on workflow facts is refused as `needs_person`, and arguments that do not evaluate as `arguments_unevaluable`, retried when a context value changes. An external request start whose organisation is no longer configured is refused with nothing held (#905).
- The worklist decides what a caller sees in the store and opens no subject
  key to decide it: tasks by role and ownership, a `patient/` token held to
  its EHR's subject keys through the EHR's blind lookup index, and a task
  whose key an erasure destroyed left out. The CDR is no longer asked per
  EHR which ones the caller's token reads. A page walks a new index in the
  draft's order and stops at its last task, and only the subject keys and
  records of the page's tasks are opened. The answer carries no total unless
  `count=true` asks for one, named in the `openehr-total-count` header, which
  reads every task the caller sees. A worklist call runs 3 statements, down
  from 5 (#917).
- `POST` and `PUT /deployment` take the governance profile's `DEPLOYMENT` as
  the body and deploy a decision module or a work plan by its `definition`
  through one path: a module's data requirements register as stored queries
  the way a plan's watched requirements do, a member that does not apply to
  the kind of definition is refused with `L-DEPLOYMENT-MEMBER`, and a module
  deployment's parameters, ceiling and new deployment of a deprecated module
  are checked at deploy time. A deployment reads back as `uid`, `version`,
  `content_hash` and the `DEPLOYMENT` with `deployed_by` and `deployed_time`
  (#934).
- Breaking: an A2b grant names the `score` outputs it covers (the
  governance profile's `AUTOMATION_GRANT.outputs`), and the score check
  acts only under a grant that names the output it commits. Grants and
  their withdrawals are rows of `/definition/{id}/approval`: a `POST` with
  `_type` `AUTOMATION_GRANT` or `GRANT_WITHDRAWAL`, each read at
  `.../approval/grant-{n}`; an approval's body names `_type` `APPROVAL`.
  `/definition/{id}/automation_grant` and its rows are gone (#936).
- The worklist pages by an opaque continuation in place of `offset`: each
  page names in the `openehr-continuation` header the place after the last
  task it considered, and the next request passes it as `continuation`. A
  page walks the order index from that place, so page 10 costs what page 1
  does, and a task that leaves or joins the list before the place no longer
  shifts the next page. A worklist request with `offset` is refused (#946).
- A deployment no longer takes `assignment_rules` or `confirming_role`,
  which nothing read, and refuses any member the governance profile's
  `DEPLOYMENT` does not declare. Retention keys a deployment's data category
  by its whole code, `terminology_id|code_string`, so one code in two
  terminologies is two categories (#971).
- `ferrohealth-server` 0.17.0 and `ferrohealth-usage-report` 0.10.0. Responses are compressed at level 3 by default, set by the new `[server] compression_level` (1 to 9), where 0.16 coded gzip at 6 and Brotli at 4. A product's own problem body keeps every member it wrote (#996).

### Removed

- The `terminology.server.fhir_version` runtime setting is gone. It admitted
  only `R4`, the release FerroTASK always speaks to the terminology server,
  so a settings document now names the server by `url` alone and a
  document that still carries `fhir_version` is refused as an unknown
  member (#823).
- `POST /decision_trigger` and the `DECISION_TRIGGER` body. A request to
  `POST /evaluation` that names no module and carries a `context.trigger`
  evaluates every deployment the trigger binds and answers `200` with one
  `EVALUATION_ANSWER` per deployment (#896).
- Committing a `score` output is the one act a decision module makes
  without a person (CDS 3.0.0 draft master03). The action classes
  `worklist_priority` and `task_cancel` are outside the closed list, so a
  module or a `systems` operation that names one is refused, and a grant
  covers `score` alone. A contest's outcome is `upheld` or `superseded`, and
  `PATCH /task_execution/{uid}` takes a priority code, no `null` (#899).

### Fixed

- A listing, a change set and a history page ask the CDR about each
  distinct EHR once, at most 8 at a time, where they asked about every
  record's EHR one call after another; a page of 20 executions no longer
  makes 20 sequential CDR calls (#1018).
- `GET /work_plan_execution` reads a page from the store a slice at a
  time over an index on the listing order, with each execution's record
  in the same statement, and stops once the page is full. It used to read
  every execution and open each record in a statement of its own before it
  paged. The offset, the order and the refusals are unchanged (#1023).
- After a restore, the journal replay writes again each user mapping
  proposal, approval and retirement of the lost window. Before, the replay
  refused the window at the first one (#696).
- A commit whose composition names a professional as its composer by an
  identifier keeps that identifier and the composer's relationship on the
  version the CDR stores. FerroTASK takes the `openehr-*` crates at 0.14.1,
  whose FLAT form of a composition carried neither before (#713).
- Activation evaluates the definition's `WORK_PLAN.timeline_origin` over
  the execution's context values and arms every relative timer against it,
  in place of the activation time. A date and time with no offset is placed
  in the execution's zone, an origin set by `update_execution` before
  activation is kept, and an origin that is unknown, of another type or no
  instant refuses the activation. A context variable of a BASE date, time,
  date and time or duration type now takes its value as its ISO 8601 text (#727).
- A task execution starts with the `priority` of its task, else of the task
  definition the task refines, and its creation event carries it, so the
  worklist orders the task by that priority. Before, every task execution
  started with no priority (#741).
- The A2b run-time checks read a module's automation ceiling from its
  `intended_use`, where CDS 3.0.0 draft master03 places it, so a deployed
  module's `worklist_priority` act no longer fails on its canonical bytes (#744).
- `replace_execution` accepts a newer version of the running execution's
  definition: the store compared the complete identifiers, version
  included, so it refused every real replacement (#769).
- The commit lane now re-runs an unattended score's run-time checks before
  each write: the grant, retirement, halts, both ceilings, the switch and the
  CDR's declaration. A score whose authorisation ended after its intent is
  held with the refusal class `unauthorised`. It is never written, and its
  act record joins no decision record (#799).
- `serve`'s scheduler ends each hold whose `hold_until` has passed with its
  `hold_expired` event and applies the hold's outcome to the held task, as
  the PROC 2.0.0 draft's `HOLD` ends by expiry. A global halt, the halt of
  the execution's artefact, safe mode and a suspended execution hold a hold
  as they hold a timer, and replicas end each hold once (#814).
- The quickstart header of `compose.yaml` makes the journal keys and their certificates with the released server image, the tag its services pull, and the release plan refuses a header that names another release (#831).
- A group execution seals each record that names a patient under that
  patient's own key. Before, a timer or an act that reached a task focused
  on a patient failed as unsealed. An erasure ends the erased patient's
  members of a group execution as tombstones in the clear, the rest of the
  group runs on, and `read_history` returns the patient's events as
  `erased` placeholders while the chain still verifies (#848).
- A pending trigger proposal is withdrawn once no state trigger of its item holds. Before, it stayed pending after its condition stopped holding (#853).
- Marking a required task in error while its group is open creates a new execution of it in `planned`, recorded by the engine. Before, none was created (#854).
- A change of a watched archetype now reads the variable again. Reaching an
  item arms a watch for each requirement of an `on_change` variable its
  waiting conditions read, and each scheduler tick reads the due variables
  again through their populating call under the service identity,
  re-evaluating only the conditions that read them. Before, no watch was
  armed and no re-read was taken (#855).
- A published decision module uploaded through `POST` on the CDS definitions
  route keeps its `authentication`: the store holds it beside the canonical
  form, the content hash stays the SHA-256 of the canonical form, and the
  hooks catalog, the next upload and the module's read verify and return the
  module with its signature, so the catalog serves the module's hooks under
  its trusted key (#911).
- The OpenAPI document describes the body of `POST /callback_notification`
  as the server reads it: a `CallbackBody` whose `notification` is the
  `CALLBACK_NOTIFICATION`, with the optional `output` FLAT document and the
  optional `outputs` a system call's `output_map` binds (#914).
- The CDS 3.0.0 draft schema's `RM_ENTRY_CLASS` enumeration lists the five
  entry classes its table gives, `OBSERVATION`, `EVALUATION`, `INSTRUCTION`,
  `ACTION` and `ADMIN_ENTRY`; it was empty. The draft schema generator now
  reads a class-name item and refuses an enumeration row it cannot read or
  a table that lists no item (#918).
- A worklist task of an EHR the caller's own token does not read in the CDR
  is never shown (EHDS Art 8). The CDR is asked once per distinct EHR on the
  page per request, and each answer is kept in memory for 60 seconds per
  token subject and EHR. A page short of readable tasks is refilled from the
  next slice, at most 5, then answers short; the `openehr-continuation`
  header names where the next page continues. The `count=true` total is an
  upper bound that no CDR restriction lowers (#930).
- A template's `C_DATE` or `C_DATE_TIME` pattern is read without regard to
  case, so the time predicate's lower literal is written to the day for a
  pattern spelled `yyyy-mm-ddTHH:MM:SS`, as the reference CDR spells it (#935).
- The retrieve reads every row of a data requirement's query. The query is
  ordered by the composition's version uid and read in pages of 1,000 rows
  until a short page, so a CDR that serves at most a page of an unbounded
  query, 10,000 rows on the reference CDR, no longer cuts a subject's
  history short. The re-read of a watched requirement pages the same way (#940).
- The lost-window reconciliation after a restore and the commit key lookup
  read every page of their queries in a fixed order, and a `QUERY_CALL`
  whose stored query selects a whole page of rows (1,000) is refused, so
  no CDR read takes a partial result for the whole (#951).
- A work plan or task definition that sets `confirmation = none` on a move
  derived from patient data is refused when it loads, with rule D10 and the
  member's JSON pointer: a start, exit, choice, state trigger or dispatch
  whose condition, guards or arguments read a patient-derived variable
  always waits for a person (#989).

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

