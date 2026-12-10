<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Worker discipline: the standing rules for every agent

Every agent working in FerroTASK, the orchestrator and each worker, follows
these rules. They are what the other FerroHEALTH products learned the hard
way; `.claude/memory/lessons-from-the-family.md` lists each lesson with the
incident behind it. Where a tool can hold a rule, it does, and the rule names
the tool. The rest is judgment, and review holds it. These rules extend
`issue-workflow.md`, `testing.md`, `reliability.md` and `ci-cd.md`; they do
not repeat them.

## Setup

- Read `CLAUDE.md`, the rules under `.claude/rules/` and the memory index
  `.claude/memory/MEMORY.md` before the first change.
- Read an issue with `gh issue view <n> --json title,body,comments`, never
  `--comments`.
- Work only in the active milestone (`active-milestone-only.md`). If a write
  to the tracker is refused, say so in the report and do not work around it.
- A worker spawns no subagents and never tags, publishes or dispatches a
  workflow. The orchestrator owns those.

## Where things go

- **Worktrees:** `<repo>/.claude/worktrees/<worker-id>-<slug>`, made with
  `git worktree add` from the repository root, never a sibling folder and
  never the scratchpad (`worktrees-in-repo.md`).
- **Scratch files:** `<scratchpad>/<worker-id>/` only, never the scratchpad
  root (`worker-scratch-subfolders.md`). The orchestrator's brief names the
  scratchpad path.
- **Removing a worktree:** run `cargo clean` in it, then plain
  `git worktree remove`. The `worker_discipline` hook refuses `--force`.

## Commits, branches and pull requests

- **Every commit is signed.** The `worker_discipline` hook refuses
  `--no-gpg-sign`, `commit.gpgsign=false`, any change to the signing
  configuration, and a commit made through the GitHub API (`git/commits`,
  `contents`, `createCommitOnBranch`), which is unsigned for the owner's
  account.
- **No commit message line opens with a git header word** (`tree`, `parent`,
  `author`, `committer`, `gpgsig`, `encoding`, `mergetag`): the merge queue's
  squash commit then fails its signature check. The hook refuses it.
- **Stage explicit paths.** Other sessions share the tree, so the hook
  refuses `git add -A`, `git add --all`, `git add .` and `git commit -a`.
  Check `git branch --show-current` right before committing, and name a
  worktree with `git -C <absolute path>`: a `cd` inside a compound command
  once sent a checkout and a push to the wrong worktree.
- **Do not squash locally.** The merge queue squashes. A
  `git reset --soft origin/main` on a branch behind `main` turns the commit
  into a revert of everything `main` gained since.
- **Bring a branch up to date with a signed local merge.** `git fetch` and
  `git merge origin/main`, then a plain push. Never `gh pr update-branch` or
  the GitHub "Update branch" button (both write an unsigned commit), never a
  rebase of a pushed branch, never a force push, `--force-with-lease`
  included. The hook refuses all of them.
- **Open one pull request at a time** and merge `main` in before the next
  (`no-stacked-prs-squash-queue.md`). Arm auto-merge the moment it is open,
  as its own command (`gh pr merge <n> --auto`, `pr-auto-merge.md`). Never
  `--admin`; `.claude/settings.json` denies it.
- **Own every pull request you opened** until it merges: arm auto-merge if
  it is off, fix a failing check, merge `main` in on a conflict
  (`workers-own-every-open-pr.md`). Check its CI at most once every ten
  minutes.
- **Never write "closes #N" or "fixes #N" in prose.** Only the pull request
  body's own `Closes #N` lines close issues, one keyword per issue.
- **Add the changelog fragment** the change needs (`changelog.md`).

## Budgets and tests

- **Never weaken, skip or delete a test, and never raise a budget,** a
  ratchet baseline, a timeout or a threshold, to get a change through. If a
  budget cannot be met properly, stop and report the numbers to the
  orchestrator; only the owner moves a budget.
- **A test never depends on timing.** No wall-clock sleep, no `Instant::now`
  bound, no "it finished within N ms" in an engine-crate test: time comes
  from the injected clock, and a wait becomes a deterministic seam (a
  channel, a notification, a clock the test moves).
  `scripts/checks/test-timing.sh` holds `crates/*`.
- **The local gate mirrors CI verbatim.** Before trusting a green local run,
  compare its command with the CI step's `run:` line. A change that tightens
  a shared script checks every workflow that calls it.

## The shared machine

- **Containers take the podman lock.** Before a container run, a load step
  or removing shared containers, take `<scratchpad>/podman-load.lock`
  atomically: write `<worker-id> <date>` to a file of your own, `ln` it to
  the lock name, unlink your file either way. Release with `unlink`; never
  leave an empty lock (`podman-load-lock.md`). The `worker_discipline` hook
  refuses removing containers, volumes, pods, images or networks, and
  `compose down`, while no lock is held.
- **Nothing builds during a measured window.** A perf or load step runs on
  an idle machine under the podman lock; a compile beside it halves the
  numbers.
- **Stop a process by the PID you started**, or by its task id. The hook
  refuses `pkill`, `killall`, `kill %job` and a `kill` that looks its target
  up with `pgrep` or `pidof`: a name matches every worker's run.
- **Every wait loop has a bound:**
  `timeout 3600 bash -c 'until …; do sleep 30; done'`. The hook refuses an
  `until` or `while` loop that sleeps outside `timeout`. Two workers' bare
  loops once ran for over a day.
- **Stop every background task you started before you report,** by its
  task id, and list each one in the report with its exit. Checking with
  `pgrep` is not enough. No tool can see a session's tasks; this one is
  yours.
- **Hand-edits stay out of generated and vendored files.** The
  `protect_generated` hook refuses a Write or Edit of a file whose first line
  carries `@generated` and of a vendored file under `docs/specs/<corpus>/`
  other than its `PROVENANCE.md` and `patches/`.

## Design

These are judgment. Each one is a design problem a family product had to
undo.

- **A specification mistake is patched, never mapped.** Fix the text with a
  zero-context patch named by its `errata` issue and read one name. Never an
  alias, a mapper or an "accept both" reader for the wrong and the right
  spelling. `scripts/checks/errata.sh` holds the patches and their one
  `Issue:` header; `scripts/checks/one-form.sh` refuses a serde or clap
  alias.
- **One accepted form for every machine-read header, field, flag and
  name.** A second form accepted "for robustness" is a second contract
  nobody tests.
- **Correctness never depends on a configuration toggle.** A switch may
  choose a policy the owner approved (`ferrotask-owner-decisions.md`), never
  whether the engine is right. If the safe behaviour needs a flag to be on,
  the flag is the defect.
- **Settings are runtime data with one schema,** never a file format that
  grows a key every release. A key that a release renames or removes is
  deleted with no compatibility shim (`no-compat-shims.md`).
- **The store schema is edited in place until v0.1.0.** It is a small set
  of per-purpose files under `crates/ferrotask-store/migrations/` (roles,
  artefacts, runtime, history, erasure, journal, settings, grants), each
  creating its objects in their final form. A change to a table goes into
  the `CREATE` in its file, and a grant into the grants file; a new file
  only for a new purpose. No `ALTER TABLE` of an earlier object, no `DROP`
  of one, no review-named file. A database made before v0.1.0 is recreated,
  never upgraded; from v0.1.0 on, changes are forward-only migrations
  (`store-schema-in-place.md`).
- **The design record states the design as it is.** Review rounds, their
  findings and their fixes live on the issues and pull requests;
  `scripts/checks/design-record.sh` refuses review history in `docs/` and a
  markdown errata or profile record beside the issues.
- **When each review round adds machinery, simplify.** A design that needs
  a new mechanism to answer every finding has the wrong shape; step back and
  find the smaller one (the journal outbox replaced the store's growing
  special cases).
- **What CI checks gates the merge.** Every `ci.yml` job feeds `conclusion`,
  and the functional jobs (lint, guards, rustfmt, clippy, tests, cargo-deny)
  run in the merge queue. `scripts/checks/ci-gates.sh` holds both.

## Writing

- No em dashes. Plain sentences (`writing-style.md`).
- Comments describe the code as it is, never its history
  (`lean-comments-no-history.md`).
