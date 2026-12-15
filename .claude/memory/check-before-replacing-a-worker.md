---
name: check-before-replacing-a-worker
description: A resumed worker may still act after a "finished" notification; check its repo, PRs and worktree before starting a replacement
metadata:
  type: feedback
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

A worker messaged after its hand-back can resume and act even when the notification right after says "finished". On 2026-12-14 that caused a duplicate FerroBRIDGE PR (#2791 beside #2792) and two workers in one FerroEHR worktree.

**Why:** two workers on one branch or worktree overwrite each other's uncommitted work and double CI load.

**How to apply:** before starting a replacement, look for the original worker's PRs, commits and worktree state (and its tool count still rising); if it is alive, stop it with TaskStop first, then brief the replacement with what it left.
