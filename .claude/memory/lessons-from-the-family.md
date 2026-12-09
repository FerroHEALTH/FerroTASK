---
name: lessons-from-the-family
description: Each problem the other FerroHEALTH products ran into, in one line with its source, and the hook, guard or rule that now keeps FerroTASK from repeating it (owner, 2026-12-09)
metadata:
  type: feedback
---
<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->
The owner asked on 2026-12-09 that FerroTASK's agents never run into the problems the other products did, with each lesson enforced by a tool wherever one can hold it (#276). The rules are in `.claude/rules/worker-discipline.md`.

**Held by the `worker_discipline` hook** (`.claude/hooks/worker_discipline.sh`):
- `gh pr update-branch` writes an unsigned merge commit the ruleset blocks (FerroEHR #3432, again this session).
- A commit made through the GitHub API is unsigned for the owner's account (FerroEHR, 2026-09-14, `api-commits-are-unsigned`).
- A force push overwrote a sibling PR's branch (FerroTERM #674 and #676); workers force-pushed and rebased pushed branches this session.
- A commit message line opening with a git header word failed the queue's signed squash (FerroEHR #5233 and #5245).
- `git add` and `git commit -a` swept another session's files into a commit (FerroEHR, 2026-07-08 and 2026-08-06).
- Bare `until … sleep` loops ran for over a day, and `pgrep -f` loops matched themselves for hours (this session; FerroBRIDGE `worker-wait-loops`).
- `pkill -f` stopped every worker's run of a script (FerroBRIDGE, 2026-10-16; this session).
- Shared containers were removed outside the podman lock (this session; FerroEHR #7119).
- `git worktree remove --force` (the standing worker rules, 2026-12-08).

**Held by the `protect_generated` hook and `scripts/checks/generated-files.sh`:**
- A hand edit of generated or vendored output drifts from its source (FerroEHR #4203; `.claude/rules/vendored-inputs.md`).

**Held by CI guards** (each with a self-test in the `guards` job):
- Tests that slept or bounded themselves by time failed on loaded runners (FerroBRIDGE #1504, FerroAUDIT #354, FerroSYS #291; FerroTASK #175 added the clock seams): `scripts/checks/test-timing.sh`.
- A spec mistake was handled with an alias accepting both names instead of a patch (FerroTASK #218): `scripts/checks/one-form.sh` and `scripts/checks/errata.sh`.
- A patch header accepted two forms where one should be (FerroTASK #228): `scripts/checks/errata.sh`.
- Review history was narrated in the design record across thirteen review rounds (FerroTASK #150 to #213): `scripts/checks/design-record.sh`.
- Stale markdown errata and profile records drifted from the issues (FerroTASK #228): `scripts/checks/design-record.sh`.
- The release rehearsal ran without gating the merge (FerroTASK #211): `scripts/checks/ci-gates.sh`.
- Clippy and the test compile skipped the merge queue and a semantic conflict reached main (FerroBRIDGE #2734, FerroTERM #1835, FerroEHR #7350): `scripts/checks/ci-gates.sh`.
- Docker mounted file secrets with modes the database could not read, and the role script made users with empty passwords (FerroTASK #205): the role script refuses an empty secret, and the release rehearsal that runs compose gates the merge (`scripts/checks/ci-gates.sh`).

**Held by `.claude/settings.json`:** `gh pr merge --admin` is denied (`admin-bypass-stays`).

**Held by the rule only** (no tool can see it):
- PRs left without auto-merge and conflicts nobody watched (FerroBRIDGE #953; `workers-own-every-open-pr`, 2026-11-03).
- Background tasks left running at hand-back (this session).
- Budgets raised without the owner (FerroEHR #6517 and #7281; this session).
- The TOML configuration churned every release, now runtime settings (this session).
- Correctness that depended on a configuration toggle (this session).
- A design-review loop that grew machinery each round, settled by simplifying to the journal outbox (FerroTASK #195).
- A local gate line missing a CI flag let defects through, and a tightened script broke a caller nobody checked (FerroEHR #2832 and #2840).
- A soft reset onto a moved base reverted another PR's migration (FerroEHR #3265).
- A compile during a measured window halved a stress knee (FerroEHR, 2026-07-25).
