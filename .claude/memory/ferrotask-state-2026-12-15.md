---
name: ferrotask-state-2026-12-15
description: FerroTASK state on 2026-12-15 that the tracker does not spell out: v0.0.5 is tagged with a draft release, the v0.0.6 timing call, the builder as its own app, the review follow-ups across repos, the pgp wait and the measured performance
metadata:
  type: project
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

**v0.0.5 is tagged at `922ad23d`, but not finished.** Its container images are published. The GitHub release is still a draft and the v0.0.5 milestone is still open, because the release A/B performance gate could not judge a 60 s window. #1033 fixed the gate by measuring 480 s. The fix ships forward in the next release, because a pushed tag is never moved ([[never-delete-tags]]).

**Owner decision pending:** whether to cut a quick v0.0.6 now (which moves the console to v0.0.7) or to wait until the console work is in.

**#1036, the builder:** a SMART App Launch 2.2.0 client with standalone and EHR launch, used to author work plans and task definitions only. It reads no patient data and is drawn on FerroUI. It is its own app, not a console mode (decided on #1036): the console keeps its OIDC operator sign-in and its no-patient-data guarantee rests on the app's shape.

**#84, the v0.0.6 review:** its fourteen findings are fixed in the record by #1039. Follow-ups: #1038 (problem types in the OpenAPI document), FerroHEALTH/FerroSMART#1253 (`private_key_jwt` in `ferrohealth-session`; the console uses a client secret until then) and FerroHEALTH/FerroUI#724 (the plan graph component, which #88 waits on).

**pgp 0.22 (#1035)** waits on FerroHEALTH/FerroSYS#677: `ferrohealth-openpgp-pq` 0.1.0 pins pgp 0.21, so both move together once its 0.2.0 is out.

**Performance, as measured:** CPU per request fell from 35.8 to 6.4 ms, idle transactions from 12.6 to 1.78 a second, and allocations per commit from 83 to 26. The commit-lane allocation budget is the test `crates/ferrotask-cdr/tests/body` (ceiling 30). The listing runs one SQL statement per page.

**How to apply:** read this before the next FerroTASK release or v0.0.6 planning step; finish v0.0.5's release and milestone once its gate can be judged, and keep the budgets above as the floor a change must not regress.
