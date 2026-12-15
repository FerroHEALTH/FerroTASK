---
name: close-superseded-prs
description: the orchestrator closes a PR itself when another merged PR delivered all of it, with a "Delivered by #N" comment (owner 2026-12-13, every family repo)
metadata:
  type: feedback
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

When a pull request is empty against main, or every commit of it landed
through another merged PR, the orchestrator closes it itself with a comment
naming the PR that delivered it (`gh pr close <n> --comment "Delivered by
#N."`), then removes its worktree after `cargo clean`. Owner, 2026-12-13,
after closing FerroTASK #857 and #847 by hand: "you can also do this next
times you self okay!! please you have full control!"

**Why:** an empty PR left open clutters the queue and the sweep, and the owner
does not want to be asked for routine housekeeping.

**How to apply:** check first that the PR's diff against main is empty or
that its commits are in the delivering PR; workers still do not close PRs
themselves (a worker reports, the orchestrator closes). Related:
[[decide-dont-ask]].
