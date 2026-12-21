---
paths: ["app/ferrotask-console/**"]
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# The FerroTASK console's own rules (`app/ferrotask-console`)

The console is a Laravel for Rust app (`laravel-rust`, pinned `=0.4.0`)
whose pages are React components that Inertia hands their props, drawn with
`@ferrohealth/ui`, the family's React library on shadcn
(FerroHEALTH/FerroUI), pinned exactly in the console's `package.json`. No
specification governs the rendering stack: the owner's decision of
2026-12-18 for every FerroHEALTH console. The design of record is the
approved canvas of the FerroTASK screens (`TASK-*`) and
`docs/architecture.md` section 12; the rebuild is tracked on #1366.

The family's console rules come first and are not repeated here:
`AGENTS.md`, the playbook `.claude/rules/console-laravel.md`, the skills
`console-components`, `console-i18n`, `console-props-privacy`,
`console-sign-in` and `console-screens-in-ci`, and FerroUI's `docs/api.md`
and component rules at the tag of the pinned version. This file keeps what
is particular to FerroTASK's console.

## 1. The library leads the UI

- **FerroTASK writes its own pages and the parts only it has** (the plan
  graph's node types on FerroUI's React Flow layer, a task's lifecycle
  state), composed from the library's primitives. Everything else is
  `@ferrohealth/ui`'s, and a gap is an issue on FerroHEALTH/FerroUI named
  on the FerroTASK issue that waits on it, never a local copy, a shadow
  component or a stylesheet override.

## 2. The shape

- **A client of FerroTASK over HTTP and nothing else.** Every request goes
  to the operator API under `/ferrotask/operator/v1` or the REST API under
  `/ferrotask/rest/openehr/v1`, sent from the console's server with the
  signed-in person's own access token. The console links no workspace crate
  beside `ferrotask-operator-api`, so it never runs the engine, the store or
  the CDR adapter. A page that needs what the server does not serve gets a
  server issue first, and never draws data the server did not send.
- **A route is a handler that renders an Inertia page** with typed props
  from the console's view models, never a `serde_json::Value`. A part a
  page reads that failed is drawn as the library's error state beside the
  parts that read, with the server's status and refusal class.
- **Every word is a message** of the console's catalogs; the server sends
  data and stable codes, never prose.
- **A form is an Inertia form** that posts to the console and is answered
  with a `303` back to its page; a refusal is drawn on its field with its
  rule or `L-` code.

## 3. Privacy guarantees, each held by a test

- **No patient's identity and no clinical value on any page** (section 12,
  owner decision 8): no patient name, identifier, EHR id or clinical value
  reaches a prop, a URL, the history or a log, and no page offers an action
  that resolves an instance to a patient. The console is never used for
  patient care: no page claims a task, decides a proposal or acknowledges a
  hold.
- **No token in any answer**: the access token, the refresh token, a code
  and a verifier stay in `ferrohealth-session`'s server-side session.
- **`Cache-Control: no-store` and a nonce-based Content-Security-Policy on
  every answer**, prefetch off, and Inertia history encryption on every
  page, cleared on the signed-out and session-expired pages.
- **No clinical value, token or password in a log line, a `Debug`
  rendering or an error**: a refusal from the server is logged by its
  status and refusal class only.

## 4. Tests and screens

- **Rust:** `cargo nextest run -p ferrotask-console` drives the app
  in-process against a `wiremock` OpenID Provider and FerroTASK server.
- **Browser:** CI's `console` job runs the formatter and linter, the type
  check, the unit tests, the build and `npm audit`, then Playwright and axe
  at WCAG 2.2 AA on a desktop and a phone, light and dark, into the
  `console-screens` artifact.
- **Every page is checked on its CI screenshots against the canvas**
  before its pull request merges, and improved where it differs. The
  browser run is CI's, never a shared machine's.
