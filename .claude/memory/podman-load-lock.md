---
name: podman-load-lock
description: workers that run containers or a kind cluster on the shared podman machine take turns through one lock file; how to take, hold and release it
metadata:
  type: feedback
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

Several workers share the one podman machine. A measured load step, a
deployment probe, a Kubernetes test on kind or a large seed takes the podman
lock first, so two of them never run side by side (the orchestrator, from
2026-11-16; briefs called it "the v6-common podman lock rule").

**How to apply:**
- Take and release it only through `<scratchpad>/podman-lock.sh take <worker> [max-wait]` and `podman-lock.sh release <worker>` (since 2026-12-14). The script refuses a symlinked lock and releases only its caller's own lock.
- The lock is `podman-load.lock` at the root of the session scratchpad, the
  one path every worker's brief names. Take it atomically, with your name in
  it from the first instant: write `<worker-id> <date>` to a file of your own
  beside it, then `ln` that file to the lock name, and unlink your file
  either way. `ln` refuses when the lock exists, so if it fails another
  worker holds it:
  `printf '%s %s\n' <worker-id> "$(date)" > "$lock.<worker-id>" && ln "$lock.<worker-id>" "$lock"; unlink "$lock.<worker-id>"`.
  A `set -o noclobber` write is not enough: a writer stopped between creating
  the file and writing it leaves an empty lock with no owner. Never `ln -s`:
  on 2026-12-13 a symlink named after a worker resolved to that worker's
  scratch directory, every other `ln` then wrote into the directory and the
  lock excluded nobody. Never chain the take and the cleanup with `;` so a
  failed take removes the holder's lock: remove only your own `$lock.<id>`.
- An empty lock, or one that names no worker, is reported to the
  orchestrator and never taken over: only the orchestrator clears it.
- Wait with a bounded loop (`until … ; do sleep …; done`, with a limit),
  never `pgrep -f` on a string the loop itself contains.
- Hold it for one sweep at most: one probe run, one load step, one cluster
  test. Release it between steps, so other workers get their turn.
- On teardown, remove your containers and volumes (`rm -f -v`, or
  `docker compose down -v`) and your kind cluster, then release the lock with
  `unlink "$lock"` once you have checked it still names you. Never truncate
  it (`: > "$lock"`): an empty file is still a lock, held by nobody.
- Builds, `cargo` runs and seeding a small fixture need no lock.
- A measured baseline additionally needs a quiet host
  ([[quiet-host-perf-runs]]); the lock alone does not make one.

The shared FerroEHR test database (`ferroehr-testkit-pg19`) is for nextest's one-process-per-test runs. Never run FerroEHR's whole `it` suite under plain `cargo test`: all ~1,236 tests then share one process, each keeps its own pool, and they exhaust the 400 connections for every worker (2026-12-14). Heavy or whole-suite runs go to a worker's own container through `FERROEHR_TEST_PG_URL`, removed afterwards.
