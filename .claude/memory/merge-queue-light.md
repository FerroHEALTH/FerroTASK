---
name: merge-queue-light
description: The merge-group run is light (the guards, rustfmt, cargo-deny, clippy, the crate-version guard and a unit-test smoke set); the full suite runs on the pull request and on every push to main (owner 2026-11-25, clippy again 2026-12-09)
metadata:
  type: project
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

Owner's ruling for the whole family (2026-11-25): the merge queue must be
fast. The pull request already ran the full suite, so the merge_group run
does not run it again. Queues of about ten entries dropped pull requests at
the 60-minute check timeout when every group re-ran the full tests, e2e,
perf and coverage.

In merge_group, FerroTASK's `ci.yml` runs `lint`, `guards` (the
crate-version guard among them), `rustfmt`, `cargo-deny`, `vex`, `clippy`
with and without every feature, and in the `nextest` job a smoke set: every
test target compiled with every feature (`cargo nextest run --no-run`), and
only the unit tests run (`--lib --bins`). The compile stays in the queue: on
2026-11-25 two FerroBRIDGE pull requests that each passed alone merged on
top of a third and broke a test binary on `main`. The full nextest runs, the
doctests, the per-member build, `rustdoc`, `e2e` and the release rehearsal
carry `github.event_name != 'merge_group'` in their job or step condition,
so they start no runner or no step. `conclusion` keeps its name and reads a
skipped lane as a pass, so the rulesets need no edit.

Clippy runs in merge_group too (owner 2026-12-09, FerroHEALTH/FerroEHR#7350,
superseding the 2026-11-25 skip): two pull requests that each pass clippy
can fail it together, as one pair did on FerroEHR's `main` on 2026-12-08.
`scripts/checks/ci-gates.sh` refuses a job-level merge-group skip on any of
the functional jobs (lint, guards, rustfmt, clippy, nextest, cargo-deny).

**How to apply:** a new lane that compiles beyond the smoke build, measures,
or starts a container or a browser runs on the pull request and on main and
is skipped in merge_group. A cheap guard that reads the merged tree (the
ratchets, the changelog and crate-version guards) runs in merge_group too.
Never change a threshold or a corpus to save time.
