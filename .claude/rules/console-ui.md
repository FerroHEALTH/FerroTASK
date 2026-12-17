---
paths: ["app/ferrotask-console/**"]
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Console rules (`app/ferrotask-console`)

**FerroUI leads the console's UI.** FerroUI (`ferrohealth-ui` on crates.io,
repository FerroHEALTH/FerroUI) is the family's component library and the
one source of its console design and component rules. Read these first,
before any console change:

- the consumer guide, [`docs/consoles.md`](https://github.com/FerroHEALTH/FerroUI/blob/v0.6.14/docs/consoles.md):
  how a console takes the library, what it keeps local, the top bar's
  search wire, the session's end and how it moves to a new release;
- the component rules, [`.claude/rules/console-ui.md`](https://github.com/FerroHEALTH/FerroUI/blob/v0.6.14/.claude/rules/console-ui.md):
  the mandates (§0), the interaction contract (§1), templates and markup,
  modules, forms, tables and paging, accessibility to WCAG 2.2 AA, tokens
  and themes, testing (§10), the script budget (§12) and the catalogs (§13);
- the reviewed design, [`design/README.md`](https://github.com/FerroHEALTH/FerroUI/blob/v0.6.14/design/README.md)
  and [`design/COMPONENTS.md`](https://github.com/FerroHEALTH/FerroUI/blob/v0.6.14/design/COMPONENTS.md)
  (the component IDs, the family rules, the page templates).

**The pin decides the version you read.** The console pins
`ferrohealth-ui = "=0.6.14"` (root `Cargo.toml`, `docs/VERSIONS.md`), so
every document above is read at the tag `v0.6.14`, and the links move with
the pin. FerroUI's `design/` is the only design source.

**Nothing FerroUI has or should have is built here.** A missing component,
a wrong behaviour in one, a stylesheet override or a script the console
would need is filed on FerroHEALTH/FerroUI (label `component`) and linked
from the console's issue; the console keeps its current part meanwhile and
takes the library's when the pin moves. Never a local copy, a shadow
component, a local stylesheet or a hand-written script. A worker may build
the component in FerroUI itself (`.claude/memory/ferroui-in-scope-for-components.md`).

This file keeps only what is particular to the FerroTASK console, whose
design is `docs/architecture.md` section 12. The oracles for markup and
behaviour are the HTML Living Standard, CSS and WCAG 2.2, and for the
server the axum documentation at the pinned version, never memory. No
specification governs the console: our own design.

## 0. Console mandates (absolute)

- **Server-rendered HTML, FerroUI's modules and nothing else.** Every page
  is one document drawn whole on the server from FerroUI's components. The
  only script is FerroUI's loader and its modules, served from this origin
  under `ferrohealth_ui::serve::PREFIX`; the console writes no JavaScript,
  no inline `<script>` body, no `on*=` attribute, no `style` attribute and
  no `<style>` element. Every response carries `ferrohealth-server`'s
  `ConsoleHeaders::server_rendered`: `default-src 'self'; script-src
  'self'; style-src 'self'`. No WebAssembly and no npm.
- **API boundary:** the console reaches FerroTASK only over its REST and
  operator APIs, with the signed-in person's own access token. It links no
  workspace crate beside `ferrotask-operator-api`
  (`tests/it/boundary.rs`), so it never runs the engine, the store or the
  CDR adapter. It takes the draft models from the published `openehr-proc`
  and `openehr-cds`.
- **No patient's identity and no clinical value on any page.** No patient
  name, identifier, EHR id or clinical value is drawn, and no page offers
  an action that resolves an instance to a patient (section 12,
  `tests/it/leakage.rs`). A document that carries a field the operator API
  does not define is refused before anything is drawn.
- **A request that is not a safe method** passes
  `ferrohealth_server::same_origin` first. Sign-in, callback, sign-out and
  token renewal are `ferrohealth-session`'s; the console keeps no
  credential of its own in a page or a URL.

## 1. Pages and forms

- Each handler reads its request once, calls the FerroTASK server and draws
  its page through `crate::app::framed_page` (or `centred_page` for the
  sign-in), from a `crate::app::Drawn`.
- A post that changes state answers `303 See Other` to its page, whose
  `done` query names the outcome the page draws as a toast
  (`crate::pages::done`). A refused change answers its own post with the
  page, the posted fields and the failing field paths
  (`crate::pages::refused`). A refusal is drawn in the console's own words;
  no page draws the server's error body.
- A listing posts its page, size and sort and keeps them out of the URL
  (FerroUI's `console-ui.md` §0), through FerroUI's pager.
- The definitions area writes a definition as the draft's JSON and draws
  the server's dry-run refusals on the field each JSON pointer names; it
  shows no patient data, no execution and writes no access record. The
  operations area draws only the instance fields section 12 lists.

## 2. Theme and preferences

- The theme and every other display preference is a cookie of its own
  (`crate::preferences` over FerroUI's `Preferences`), posted from the user
  menu and the preferences page and read when a page is drawn; no browser
  storage.
- The console adds no stylesheet and no script of its own; FerroUI's
  stylesheet, themes and modules are served from this origin.

## 3. Strings and locales

The catalog rule is FerroUI's (its `console-ui.md` §13): no word the
console draws lives outside a catalog, and a language joins as a catalog
file with no code change. The catalogs are
`app/ferrotask-console/locales/<tag>/ferrotask-console.ftl`, embedded by
`fluent_templates::static_loader!` and looked up through `crate::locale`,
with English shipped and the fallback. The server chooses the locale once
per request, and every FerroUI part is drawn with the same `Locale`. The
guard that holds every user-facing word to the catalog is #1056.

## 4. Testing and gates

- Business logic lives out of the page functions, in plain types with unit
  tests.
- `tests/it/` drives every page through the real service in process,
  against a `wiremock` FerroTASK server: the boundary, the leakage, the
  roles, the governance, instance, halt and settings pages.
- `crate::paths::Page::ALL` is the one list of the console's pages: the
  router serves each, and `tests/it/screens.rs` fails while a page has no
  screen. The `journeys` job of `ci.yml` walks every screen in headless
  Chrome (`tests/it/journeys.rs`), and `screenshots.yml` takes each at 1440
  and 390 px, light and dark. A UI change commits the 1440 px images from
  its run's artifact after reading each one, and reads the 390 px artifact
  (`.claude/memory/ferroui.md`).
- Gates: `cargo clippy -p ferrotask-console --all-targets -- -D warnings`,
  `cargo nextest run -p ferrotask-console`, `cargo fmt`.
