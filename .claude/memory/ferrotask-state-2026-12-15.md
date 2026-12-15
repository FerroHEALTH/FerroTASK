---
name: ferrotask-state-2026-12-15
description: FerroTASK state on 2026-12-15 that the tracker does not spell out: v0.0.5 is tagged with a draft release, the v0.0.6 timing call, the builder app, the review gate and the measured performance
metadata:
  type: project
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

**v0.0.5 is tagged at `922ad23d`, but not finished.** Its container images are published. The GitHub release is still a draft and the v0.0.5 milestone is still open, because the release A/B performance gate could not judge a 60 s window. #1033 fixed the gate by measuring 480 s. The fix ships forward in the next release, because a pushed tag is never moved ([[never-delete-tags]]).

**Owner decision pending:** whether to cut a quick v0.0.6 now (which moves the console to v0.0.7) or to wait until the console work is in.

**#1036, the builder:** a SMART App Launch 2.2.0 client with standalone and EHR launch, used to author work plans and task definitions only. It reads no patient data and is drawn on FerroUI. Whether it is its own app or a mode of the console is still open.

**#84** is the architecture review gate for v0.0.6 and is in progress; the milestone's other issues wait on it ([[ferrotask-owner-decisions]], the architecture review gate).

**Performance, as measured:** CPU per request fell from 35.8 to 6.4 ms, idle transactions from 12.6 to 1.78 a second, and allocations per commit from 83 to 26. The commit-lane allocation budget is the test `crates/ferrotask-cdr/tests/body` (ceiling 30). The listing runs one SQL statement per page.

**How to apply:** read this before the next FerroTASK release or v0.0.6 planning step; finish v0.0.5's release and milestone once its gate can be judged, and keep the budgets above as the floor a change must not regress.
