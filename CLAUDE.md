<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# CLAUDE.md

**FerroTASK** is the FerroHEALTH family's task planning and decision support
server for openEHR, in pure Rust. It executes work plans written to
FerroHEALTH's Task Planning 2.0.0 draft and evaluates decision modules
written to its CDS 3.0.0 draft (`docs/drafts/`). Both read the patient's
data by archetype and template path, so FerroTASK reads from and commits to
an openEHR CDR over ITS-REST 1.1.0 and holds no clinical record of its own.
It reaches every other product, and every other product reaches it, only
over a published protocol (`.claude/memory/family-architecture.md`).

FerroTASK in prose, `ferrotask` in identifiers. Its site is `ferrotask.eu`.

## The design is recorded in `docs/architecture.md`

Read it first. It records each decision with its ground: the texts FerroTASK
implements (section 2), the pins, the models, EL through `openehr-lang`,
evaluation, execution, the store, the CDR port, the automation policy, the
API and CDS Hooks, the regulatory frame, the family crates it reuses
(section 24), operations and settings (section 25) and post-quantum
cryptography (section 26). Where a specification is silent the document
names the decision as FerroTASK's own; keep that labelling in code and docs.
Code cites its sections by number, so a section keeps its number.

- **Reuse the family's published crates, never duplicate them.** A need an
  `openehr-*`, `ferrohealth-*`, FerroAUDIT or FerroBRIDGE crate covers is
  met through that crate; a gap in one is an issue on its owning repository.
- **Nothing is scaffolded before its issues are filed**
  (`.claude/memory/owner-work-style.md`).
- **The openEHR Task Planning text is not a live standard.** PROC
  Release-1.7.0 is RETIRED, its development line PAUSED, and the text is
  CC BY-ND 3.0, so FerroTASK implements the drafts under `docs/drafts/`
  (`docs/architecture.md` section 2, `.claude/rules/spec-adherence.md`).

The build order is the milestones (`docs/architecture.md` section 18); each
`v0.0.x` milestone is a release, and v0.1.0 is the first stable one.

## Repo map

The Cargo workspace (`docs/architecture.md` section 15) has the family's
`[workspace.lints]` and `[profile.release]` in the root `Cargo.toml`, the
toolchain of `docs/VERSIONS.md`, `clippy.toml` with the banned APIs and
`deny.toml`. The library crates carry version 0.0.0 until their first publish.

- `crates/ferrotask-engine`: the engine core, no I/O (its `boundary` test
  holds it to no runtime, database or HTTP crate). The clock and CDR ports,
  the EL expression check both loaders call, UCUM quantities, the automation
  policy, the task lifecycle table, allocation, groups, repeats, timers,
  exits, proposals and holds, the decision call, the history model and the
  change lane's port.
- `crates/ferrotask-tp`: the Task Planning 2.0.0 definitions on
  `openehr-proc`'s draft model: the reader, the rules D1 to D10, both kinds'
  RFC 8785 canonical form, the library and the ADL2 templates through
  `openehr-adl`. Its `conformance` test holds `conformance/tp-cases/`.
- `crates/ferrotask-cds`: the CDS 3.0.0 decision modules, no I/O: the reader,
  signature trust, every load check with its `L-` code, the module set, the
  evaluation behind the evaluation service's ports and the modules' own test
  cases. Its `conformance` test holds `conformance/cds-cases/` to its pass
  list; its `allocations` test holds an evaluation under a ceiling.
- `crates/ferrotask-cds-hooks`: the CDS Hooks 2.0.1 wire types.
- `crates/ferrotask-operator-api`: the operator and settings documents as serde types.
- `crates/ferrotask-cdr`: the CDR port's ITS-REST 1.1.0 adapter over
  `openehr-its`'s generated client: the service identity, the onward token
  exchange for a person, the typed error and the reference CDR's change
  feed, with `wiremock` contract tests.
- `crates/ferrotask-store`: the execution store on PostgreSQL 18 or 19 over
  verified TLS 1.3: the migrations, roles and row policies, the hash-chained
  history, transitions, timers, dispatch, the signed control-plane journal
  and its sink, anchors, restore and replay, per-EHR sealing and erasure by
  crypto-shredding, settings and decision records (`docs/architecture.md`
  section 8).
- `app/ferrotask-server`: the `ferrotask` binary on the FerroSYS crates
  (`ferrohealth-config`, `-telemetry`, `-health`, `-server`). `api` is the
  REST API under `/ferrotask/rest/openehr/v1`, one address per resource
  with a record's patient in its `ehr_id`, built from one route table that
  `openapi.json` describes and the `api` tests hold equal; `smart` is the resource-server guard; `hooks` the CDS Hooks
  service; `change` the change lane; `scheduler`, `reevaluate`, `callback`,
  `deploy`, `evaluation`, `settings`, `journal`, `recovery`, `audit` and
  `usage_report` the other lanes. The subcommands are `serve`, `migrate`,
  `config check`, `healthcheck`, `artefact check`, `retention run`, `verify`, and
  the journal, anchor, restore, erasure and key commands
  (`ferrotask --help`).
- `app/ferrotask-console`: the console on FerroUI, definitions and operations (section 12).
- `tools/ferrotask-testkit`: test support, a path-only dev-dependency: the
  containers behind `FERROTASK_E2E=1` (PostgreSQL and the reference CDR, or
  EHRbase under `FERROTASK_E2E_CDR=ehrbase`), clock sidecars and the
  fixture CDR adapter.
- `tools/ferrotask-bench`: the benchmarks behind the performance badges,
  run by the `bench-*.yml` workflows into `conformance/bench/`.
- `tools/ferrotask-draft-bmm` generates the drafts' P_BMM schemas from their
  class tables; `tools/forwarders` scans for forwarders (`forwarders.sh`).
- `docs/`: `architecture.md`, `deployment.md` (the CDR grants, the scope per
  route and EHRbase compatibility), `backup-and-restore.md`, `release.md`,
  `post-market.md`, `post-quantum.md` (rendered from
  `conformance/post-quantum.tsv`), `VERSIONS.md` (the pin matrix, held by
  `scripts/checks/versions.sh`), `drafts/` (the two drafts, FerroHEALTH's
  own text), `governance/` (the FerroHEALTH governance profile, the policy
  over the drafts' hooks) and `specs/` (vendored corpora, verbatim with a `PROVENANCE.md`;
  a correction is a patch under `docs/specs/<corpus>/patches/`, and the
  issues labelled `errata` are the one record of each defect).
- `conformance/`: the TP and CDS case corpora with their pass lists, the
  benchmark results and the badge JSON `scripts/checks/conformance.sh`
  renders into the README.
- `scripts/`: `checks/` (the guards, each with `--self-test`; `affected.sh`
  picks the Rust packages a change reaches for CI), `release/` (the release
  lane, `docs/release.md`), `vendor/` (one fetch script per corpus and
  `apply-patches.sh`), `gh/` (`fields.sh`, `rel.sh`, `labels.sh`),
  `security/` (the VEX document) and `watch/` (the weekly Task Planning
  republication watcher).
- `.github/`: `ci.yml`, whose `conclusion` job is the one required check on
  `main`, the release workflows (SLSA Build Level 3), `codeql.yml`,
  `sonar.yml`, `scorecard.yml`, the benchmark lanes and the informational
  `e2e-ehrbase.yml` (`.claude/rules/ci-cd.md`).
- `docker/` and `compose.yaml` with `docker/quickstart/secrets.sh` (the quickstart every release
  attaches), `security/vex/` (the OpenVEX judgements a release needs),
  `assets/brand/`, `CHANGELOG.md` with `changelog.d/`, and the community
  set (`CONTRIBUTING.md`, `SECURITY.md`, `SUPPORT.md`, `CODE_OF_CONDUCT.md`,
  `GOVERNANCE.md`, `MAINTAINERS.md`).

## Issue workflow (the loop)

The tracker is GitHub Issues; the open issue list is the worklist
(`.claude/rules/issue-workflow.md`). Type, priority and effort are GitHub's
native issue type and the organisation's `Priority` and `Effort` fields,
and every issue is filed with `scripts/gh/fields.sh new`. A Task carries
exactly one work-kind label; domain labels (`spec:PROC`, `spec:CDS`,
`spec:openEHR`, `research`) are added as needed. Read an issue with
`gh issue view <n> --json title,body,comments`, never `--comments`.
Milestones are releases. Sub-issue and dependency edges are set only with
`scripts/gh/rel.sh` (`.claude/rules/issue-relationships.md`); there is no
roadmap board (`.claude/rules/project-board.md`). A PR declares
`Closes #N`, one keyword per issue, and is armed with
`gh pr merge <n> --auto`. Work found en route is filed and fixed before the
next unit starts.

## Model orchestration

When the session runs on Fable 5, Fable orchestrates: it owns the issue
loop, the architecture and spec-conformance judgement, and the hard
semantics (the task lifecycle, execution and evaluation, the commit to the
CDR). It fans bulk implementation and file-heavy investigation out to Opus
subagents through the `Agent` tool (`model: 'opus'`), never a `Workflow`,
up to 10 workers at once across the family. Every subagent runs on Opus;
never pass `fable`, `sonnet` or `haiku`. Tell workers not to spawn their own
subagents and to write scratch files only under their own scratchpad
subfolder. Spec questions go to `spec-researcher`, bounded implementation
to `implementer`, each handed the governing spec sections.

## IMPORTANT hard rules

- **Family rules live in `.claude/memory/` (index `MEMORY.md`).** No legacy
  support is ever kept (`no-compat-shims.md`); build the proper solution
  even when it breaks an API (`no-half-solutions.md`); a value map goes
  through the terminology server (`terminology-via-server.md`); the EHDS
  Regulation wins over a conflicting standard (`ehds-above-openehr.md`).
- **The specification text is the oracle**: the two drafts, the openEHR
  Expression Language, ITS-REST and AQL, the openEHR reference and
  archetype models, CDS Hooks 2.0.1 and SMART App Launch. Read the governing
  section before implementing or reviewing, and cite it; where none
  governs, say "no specification governs this: our own design"
  (`.claude/rules/spec-adherence.md`).
- **No clinical data leaks**: no clinical value, identifier, token or
  password in a log line, a `Debug` rendering or an error message, and no
  patient data in a fixture.
- **Never send the user's email address to any service**, a `User-Agent`
  included.
- **Never hand-edit a `// @generated` file**, here or in a dependency.
- **Comments follow `.claude/rules/comments.md`** (RFC 505 and RFC 1574,
  `// TODO(#NNNN):`, `// NOTE:` as a citation and one sentence), enforced
  by `scripts/checks/comment-style.sh`.
- **Prose follows `.claude/rules/writing-style.md`**
  (`scripts/checks/writing-style.sh` catches the mechanical half). A
  document describes the current state only: what holds and its ground,
  never what it replaced or how it changed. Git and the tracker keep the
  history.
- **Branches use conventional types** as `<type>/<kebab-case-slug>`, in a
  worktree under `.claude/worktrees/`. Every commit is signed; `main` takes
  changes only through squash-merged pull requests. Never force-push
  `main`, never merge with `--admin`. Remove a worktree once its PR merges.
- **NEVER add AI or Claude attribution** to a commit, PR, issue, comment or
  code comment. A `PreToolUse` hook blocks a commit or PR command carrying
  one.
- **Keep the changelog** through fragments under `changelog.d/`, never an
  edit of `[Unreleased]` (`.claude/rules/changelog.md`).
- **The README says what is built and what is planned.** A change that
  builds a planned item updates it in the same PR; nothing unbuilt is
  described as existing. Deep detail belongs in `docs/` or the OpenAPI
  document; `scripts/checks/doc-length.sh` holds the README, this file and
  `docs/architecture.md` to line caps that only fall.
- **Never weaken, skip or delete a test** to make a build pass
  (`.claude/rules/testing.md`).
- **Every agent follows `.claude/rules/worker-discipline.md`**: signed local
  merges, no force push or rebase of a pushed branch, bounded wait loops,
  processes stopped by PID, the podman lock, no test that depends on timing.
- **Record progress on the tracker and commit before ending a session.**

## Licence

The project's own code and text are under the Business Source License 1.1
(`LICENSE`, `NOTICE`), Licensor Cadasto B.V., Change License Apache 2.0 four
years after each version. Every first-party file carries
`SPDX-FileCopyrightText: Cadasto B.V.` and `SPDX-License-Identifier: BUSL-1.1`,
held by `scripts/checks/versions.sh`; `docs/drafts/` takes openEHR's CC
BY-ND 3.0 (text) and CC BY-SA 3.0 (schemas, examples) instead. Vendored specifications keep their upstream terms in a
`PROVENANCE.md` beside each tree (`.claude/memory/license-busl.md`).

## Working discipline (`.claude/`)

- Rules: `writing-style`, `comments`, `reliability`, `rust-style`, `testing`,
  `spec-adherence`, `vendored-inputs`, `changelog`, `issue-workflow`,
  `issue-relationships`, `project-board`, `ci-cd`, `worker-discipline`,
  `crates-publishing`, `console-ui`, `console-laravel`, `ai-code-review`.
- Agents: `spec-researcher`, `implementer`, `ui-implementer`, `ui-reviewer`;
  skills `/spec-lookup`, `/next-task`, `/phase-done`, `/phase-status` and the
  console kit's (`AGENTS.md`). Hooks: the guards named in `settings.json`,
  from `no_attribution_guard.sh` and `worker_discipline.sh` to the kit's
  `framework_skills_guard.sh`, `format_edit.sh` and `console_pins_guard.sh`.
- Memory: `.claude/memory/MEMORY.md` is the index.

## Sibling projects

All under FerroHEALTH, read-only from here: read their code, rules and
history freely, and change them only in their own checkout and pull request
(`.claude/memory/sibling-projects.md`).

- **FerroEHR** (`../FerroEHR`): the reference CDR, never a compile-time
  dependency; it publishes the `openehr-*` crates.
- **FerroSMART** (`../FerroSMART`): the SMART authorization server and the
  `ferrohealth-smart` crates.
- **FerroBRIDGE**, **FerroFED**, **FerroPIX** and **FerroTERM**: the other
  products; FerroPIX and FerroBRIDGE are the models for this repository.
- **FerroSYS**, **FerroAUDIT** and **FerroUI** (`../FerroUI`): the shared
  crates for system plumbing, audit and the console's components.
- **FerroHEALTH** (`../FerroHEALTH`): the family site and book.

## References

- Task Planning 2.0.0 draft: `docs/drafts/proc/openehr_proc.adoc`
- CDS 3.0.0 draft: `docs/drafts/cds/openehr_cds.adoc`
- openEHR Expression Language: <https://specifications.openehr.org/releases/LANG/development>
- openEHR ITS-REST 1.1.0: <https://specifications.openehr.org/releases/ITS-REST/Release-1.1.0/>
- HL7 CDS Hooks 2.0.1: <https://cds-hooks.hl7.org/2.0.1/>
- The tracker: `gh issue list --state open`.
