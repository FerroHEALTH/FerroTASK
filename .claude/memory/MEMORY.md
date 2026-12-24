<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Memory index

Every learning is a tracked file here with an index line below
([[memory-lives-in-repo]]).

- [Product scope](product-scope.md): What FerroTASK is (FerroHEALTH's PROC
  2.0.0 and CDS 3.0.0 drafts over an openEHR CDR, with its console), that it
  is released on the 0.0.x line with docs/architecture.md as the record, and
  the RETIRED and PAUSED status and CC BY-ND 3.0 licence of the openEHR Task
  Planning specifications
- [Family architecture](family-architecture.md): The FerroHEALTH family is
  separate servers that talk only over published protocols, plus shared crates
  for cross-cutting work; no product hand-writes what another product or a
  shared crate provides (owner, 2026-10-25)
- [Owner work style](owner-work-style.md): How the owner wants FerroHEALTH
  product work done (research-first, evidence-based, from first principles,
  confirm foundational decisions before scaffolding)
- [Licence: BUSL 1.1](license-busl.md): FerroTASK is under the Business Source
  License 1.1 on the FerroHEALTH terms, Cadasto B.V. the Licensor, Apache 2.0
  the Change License four years after each version; the family's published
  library crates are MIT OR Apache-2.0 since 2026-12-12, a decision that does
  not name FerroTASK's crates; every first-party file carries the SPDX header
- [Sibling projects](sibling-projects.md): The other FerroHEALTH repositories
  sit beside this checkout and are read-only prior art from here; a change one
  of them needs is made in its own checkout, branch and pull request, under
  its own rules
- [Admin bypass stays](admin-bypass-stays.md): The organisation-admin bypass
  on every family repo's main ruleset stays; never remove it, and no worker
  ever merges through it
- [Autonomous loop](autonomous-loop.md): Never stop, never wait idle, never
  ask the owner; keep working the issue list autonomously while PRs drain
- [Backlog fix comments](backlog-fix-comments.md): When a fix for a
  Cadasto/FerroHEALTH-backlog issue merges, post a proper comment on the
  backlog issue
- [Decide dont ask](decide-dont-ask.md): The orchestrator decides tracker,
  milestone, design and release questions itself and acts; it does not ask the
  owner to choose or run commands it can run
- [Efficiency first rust](efficiency-first-rust.md): The owner wants FerroEHR
  (and the family) stable, fast, low on storage, CPU and RAM; idiomatic Rust
  without needless clones, allocations or layered indirection; external suites
  (Cadasto aql-conformance, cdr-benchmark) measure it too (owner, 2026-11-16)
- [Ehds above openehr](ehds-above-openehr.md): Where the EHDS Regulation
  conflicts with an openEHR text, the Regulation wins; never undo EHDS work to
  turn a conformance row green
- [Family memories every repo](family-memories-every-repo.md): a family-wide
  owner rule is written into the .claude/memory of every FerroHEALTH
  repository through a PR, never only into the repo the session runs in (owner
  2026-11-23)
- [Family toolchain](family-toolchain.md): Every family repo pins the newest
  stable Rust as its toolchain and declares the toolchain minus one as its
  MSRV; an MSRV is only ever raised
- [Ferrohealth not in production](ferrohealth-not-in-production.md): No
  FerroHEALTH product is in production (owner, 2026-11-19), so design fixes
  are done as full refactors and rewrites, correct from the start, with no
  compatibility layer
- [Findings drive redesign](findings-drive-redesign.md): A real-world scenario
  or test that our design can't handle is a design finding (draft model or
  code), never something to work around in a fixture or probe (owner,
  2026-11-14)
- [Lessons from the family](lessons-from-the-family.md): Each problem the
  other FerroHEALTH products ran into, in one line with its source, and the
  hook, guard or rule that now keeps FerroTASK from repeating it (owner,
  2026-12-09)
- [Lean comments no history](lean-comments-no-history.md): comments are rare,
  short and describe only the code as it is; never history, old figures or the
  former design; a changed comment is rewritten whole (owner hard rule
  2026-11-23, every family repo)
- [Memory lives in repo](memory-lives-in-repo.md): Session learnings go in the
  repository's .claude/memory/ (tracked, shared by every session and
  contributor), never in a per-user directory; owner instruction 2026-09-04
- [Merge queue signed](merge-queue-signed.md): main merges through GitHub's
  merge queue (since 2026-10-17) with signed commits required; the strict up-
  to-date rule is gone, and gh pr update-branch --rebase still strips the
  signature
- [Merge queue light](merge-queue-light.md): the merge-group run is light (the
  guards, rustfmt, cargo-deny, clippy, the crate-version guard and a unit-test
  smoke set); the full suite runs on the pull request and on every push to
  main (owner 2026-11-25, clippy again 2026-12-09)
- [Mermaid diagrams](mermaid-diagrams.md): every diagram in every Ferro
  product is a mermaid block, never ASCII art; render each fence with mermaid-
  cli before a pull request (owner rule 2026-11-24, every family repo)
- [New design no legacy](new-design-no-legacy.md): In a breaking release,
  build the new design in full and keep nothing of the old one; never relay a
  worker's "kept for compatibility" choice as a question (owner, 2026-11-14)
- [Next milestone always](next-milestone-always.md): Every FerroHEALTH
  repository keeps a next milestone open after the current one, so work that
  cannot finish in the active milestone has a home
- [No compat shims](no-compat-shims.md): Refactors break APIs freely and leave
  nothing behind; no deprecated items, compat aliases, re-exports, wrappers or
  stubs, and they run bottom-up (crates first, then the app)
- [No half solutions](no-half-solutions.md): Build every issue the proper way
  it asks for, even when that needs a breaking change and a minor version
  bump; never shape a design to dodge semver
- [No workflows for workers](no-workflows-for-workers.md): Spawn workers with
  the Agent tool only, never the Workflow tool, because a workflow agent
  cannot be messaged
- [One milestone at a time](one-milestone-at-a-time.md): Every worker works
  the current milestone until it is cut; a straggler blocked outside the
  repository moves to the next one; owner 2026-10-19
- [Orchestrator files cross repo gaps](orchestrator-files-cross-repo-gaps.md):
  the orchestrator files every cross-repo gap a worker finds, without asking
  the owner each time
- [Pr auto merge](pr-auto-merge.md): Every pull request gets auto-merge
  enabled the moment it is opened (gh pr merge <n> --auto) so it lands when
  the conclusion check is green; owner instruction 2026-09-04
- [Pr backlog discipline](pr-backlog-discipline.md): Keep the open pull
  requests few and tracked; never start new work while the merge backlog is
  high, never stack PRs on unmerged branches, and check the whole open list
  every turn
- [Quickstart from release download](quickstart-from-release-download.md):
  one file and one script, compose.yaml and secrets.sh, both release assets;
  the quick start curls them, never clones and never unpacks a bundle
- [Release closes milestone](release-closes-milestone.md): The release
  workflow refuses a tag whose milestone is missing or not empty, and closes
  the milestone after every leg succeeds; after a manual or recovery release,
  check it is closed
- [Remove worktrees after merge](remove-worktrees-after-merge.md): Remove
  every agent worktree, its branches and its build folder as soon as its PR is
  merged, in every FerroHEALTH repository; never leave one hanging
- [Shared crate blockers](shared-crate-blockers.md): An issue in a shared
  family crate that blocks product work gets a milestone and a worker at once;
  every filed issue gets a milestone
- [Spec over test suites](spec-over-test-suites.md): External conformance
  suites (Cadasto aql-conformance etc.) are regression signals, never the
  oracle; the spec decides
- [Subagent reports to file](subagent-reports-to-file.md): A subagent's long
  report must be written to a scratchpad file by the agent itself; a completed
  agent cannot be resumed in this harness and a truncated result is lost
- [Terminology via server](terminology-via-server.md): Code translation in
  production always goes through the terminology server (FerroTERM is the
  reference); embedded or offline maps are for tests only
- [Verify before implementing old issues](verify-before-implementing-old-issues.md): Before assigning or building an older issue, check it against
  current main and the current spec; close what is done or obsolete with
  evidence, implement only what is still open (owner, 2026-11-16)
- [Worker cap ten](worker-cap-ten.md): From 2026-11-03 the owner allows up to
  10 concurrent implementation workers, replacing the cap of 5 that CLAUDE.md
  records
- [Worker scratch subfolders](worker-scratch-subfolders.md): Each worker
  writes scratch files under its own subfolder of the session scratchpad,
  never the root, and checks a file is its own before publishing it
- [Worker wait loops](worker-wait-loops.md): Worker briefs forbid pgrep -f
  wait loops on their own command string; check for stuck shells when the
  owner reports many running
- [Workers never idle on merge queue](workers-never-idle-on-merge-queue.md): A
  worker whose PR sits in a merge queue starts its next independent issue in a
  fresh worktree instead of waiting
- [Workers on opus only](workers-on-opus-only.md): Every subagent and workflow
  agent runs on Opus; Fable is never used as a worker model
- [Workers own every open pr](workers-own-every-open-pr.md): Every worker
  drives every PR it opened to merge, and the orchestrator sweeps all repos'
  open PRs so none sits unwatched
- [Worktrees in repo](worktrees-in-repo.md): Every git worktree in a family
  repo lives at <repo>/.claude/worktrees/<name>, never as a sibling folder
  next to the repo
- [Act on the named scope](act-on-the-named-scope.md): a bulk action on
  issues, PRs or repos covers only the repository or set the owner named; it
  is never widened to the whole family on the orchestrator's own reading
  (owner 2026-11-23)
- [Active milestone only](active-milestone-only.md): every workable issue goes
  into the release being worked on now; the far milestones (v0.1.0, v1.0.0)
  only hold work blocked on another release or upstream (owner 2026-11-24,
  every family repo)
- [Benchmark before stable](benchmark-before-stable.md): Benchmarks never
  block a release candidate, but every product measures performance against
  its previous release before a stable release; FerroHEALTH ships
  enterprise-grade, not slow, software
- [Challenge every conformance gap](challenge-every-conformance-gap.md): Every
  conformance badge, self-assessment or pass list below 100% is challenged,
  including rows marked not-applicable, upstream or partly met; none is
  accepted without spec evidence
- [Every measure a badge](every-measure-a-badge.md): Every conformance
  measurement a FerroHEALTH product makes shows as a README badge generated
  from the committed data and held by CI, as FerroBRIDGE does
- [FerroSMART v1 not yet](ferrosmart-v1-not-yet.md): Do not start work on
  FerroSMART's ferrosmart-v1.0.0 milestone until the owner says so
- [FerroTASK owner decisions](ferrotask-owner-decisions.md): decisions 1 to
  17 of 2026-12-09 (generic engine, no AI, hosting, BUSL-1.1, examples, a
  console with no patient data, the full automation policy, spec defects
  implemented properly, no consultation reply, spec patches applied at build
  time and kept in-house, TP and GDL2 models generated from FerroHEALTH BMMs
  in FerroEHR, example licences by the industry standard, issues labelled `errata` as
  the one record with no errata or profile file and patches named by
  issue), 16 (a small bootstrap TOML file, every operational setting a
  runtime setting in the store) plus no fork
  before the TP licence outcome, the architecture review gate, reuse of
  family crates, post-quantum safe from the start (17) and the three-layer
  spec drafts under openEHR's licences (2026-12-13)
- [FerroUI in scope for components](ferroui-in-scope-for-components.md):
  Workers may change FerroUI to add or improve components a product needs;
  FerroUI is no longer excluded for that
- [FerroUI](ferroui.md): every console draws in FerroUI, pinned exactly, in one
  uniform design, server-rendered, moving in lockstep with every FerroUI
  release, with screenshots read and reviewed (owner 2026-10-18)
- [File upstream reports](file-upstream-reports.md): upstream reports are
  filed on the upstream's own tracker, after an independent check against the
  current spec text (owner 2026-12-08)
- [Never delete tags](never-delete-tags.md): A pushed release tag is never
  deleted or moved; a wrong tag is superseded by the next patch version
- [No openEHR SM citations](no-openehr-sm-citations.md): the openEHR SM
  (Service Model) is never cited as an authority in any family repo, because
  SM is being deprecated (owner 2026-12-01)
- [No parking behind cascades](no-parking-behind-cascades.md): Never park
  finished work because it forces a family version cascade (a fhir-types
  minor, ihe-* bumps); run the cascade at once across the repos
- [No stacked PRs on a squash queue](no-stacked-prs-squash-queue.md): The
  FerroHEALTH merge queues squash, so stacked PRs conflict once the lower one
  lands; land one PR at a time, or let the top PR carry the stack and close
  every issue it delivers
- [No unencrypted DB traffic](no-unencrypted-db-traffic.md): No shipped
  config, compose file, probe or hosted box in the family connects to
  PostgreSQL without verified TLS; unverified_transport is an operator escape
  hatch only
- [Official specs lead](official-specs-lead.md): the EU texts and the official
  HL7, IETF and OpenID specifications lead every design; a product's own
  architecture document only records what was built and never decides (owner
  2026-11-23, every family repo)
- [Podman load lock](podman-load-lock.md): workers that run containers or a
  kind cluster on the shared podman machine take turns through one lock file;
  how to take, hold and release it
- [Re-check blocked issues](recheck-blocked-issues.md): Blocked and
  upstream-report issues are re-checked against upstream on a cadence; the
  open list never only grows
- [Releases before v0.1.0](releases-before-v0-1-0.md): Products heading to
  v0.1.0 keep cutting v0.0.x releases for work that must ship before it;
  v0.1.0 holds the stable release with full docs
- [Badge icons](badge-icons.md): every README badge shows an icon and a label from the family vocabulary (githubactions, github, the scale and shield-check pictograms, rust, docsdotrs, docker, mdbook, sonarqubecloud, europeanunion, openid, the badge-logos pictograms for specifications), held by `badge_logo_readme` in CI; owner 2026-12-09
- [Store schema in place](store-schema-in-place.md): Until v0.1.0 the store
  schema is per-purpose SQL files edited in place, with no ALTER-TABLE
  migrations; a pre-0.1.0 database is recreated (owner, 2026-12-10)
- [New specs, no migration](new-specs-no-migration.md): the new FerroHEALTH PROC
  and CDS specifications keep no migration path and no compatibility with
  PROC 1.7.0 or GDL2 2.0.1; FerroTASK is the first real implementation
  (owner 2026-12-10)
- [Check before replacing a worker](check-before-replacing-a-worker.md): a
  resumed worker may still act after a "finished" notification; look for its
  PRs, commits and worktree, and stop it first, before starting a replacement
- [Close superseded PRs](close-superseded-prs.md): the orchestrator closes a PR
  whose work another merged PR delivered, with a "Delivered by #N" comment
  (owner 2026-12-13, every family repo)
- [Publish dispatch approved](publish-dispatch-approved.md): the orchestrator
  dispatches publish-crates and publish-chart and approves the crates.io
  deployment itself once a release is ready (owner, standing)
- [FerroTASK state 2026-12-15](ferrotask-state-2026-12-15.md): v0.0.5
  released and its milestone closed, one console with a definitions area and
  an operations area (#1036), publication signed outside FerroTASK (#1062),
  the v0.0.6 and v0.0.7 split, rPGP 0.22 landed (#1071), FerroUI 0.6.12, the
  owner's overnight hand-over and the measured performance budgets
