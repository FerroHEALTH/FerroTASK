---
name: store-schema-in-place
description: Until v0.1.0 the store schema is a set of per-purpose SQL files edited in place, with no ALTER-TABLE migrations; a pre-0.1.0 database is recreated
metadata:
  type: feedback
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

FerroTASK is greenfield and nothing runs in production, so the store schema
must not grow ALTER-TABLE migration files (owner 2026-12-10). Until the first
stable release v0.1.0, `crates/ferrotask-store/migrations/` holds one file per
purpose: roles, artefacts, runtime, history, erasure, journal, settings and
grants, each creating its objects in their final form.

**Why:** sixteen migrations had grown in a few weeks, review-named files and
column type changes among them, each layered on a table no database outside
a test had ever held. The history of the schema belongs on the pull
requests, not in the files.

**How to apply:** change a table's `CREATE` in its file and a grant in the
grants file; add a file only for a new purpose. No `ALTER TABLE` of an
earlier object, no `DROP` of one, no review-named file, and no comment or
test that exists because an applied migration could not change. A database
made before v0.1.0 is recreated, never upgraded, and a release that changes
the schema says so in a `changed` changelog fragment. From v0.1.0 on, schema
changes are forward-only migrations again. See [[new-design-no-legacy]] and
[[no-compat-shims]].
