<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Rust style: idiomatic Rust

Applies to every hand-written `.rs` file in the repository. **FerroTASK is
modern idiomatic Rust of our own design**, held to the specifications it
implements: openEHR PROC (Task Planning, the Decision Language), CDS (GDL2)
and ITS-REST (`spec-adherence.md`). Existing GDL2 and Task Planning tools are
prior art: read them for how a problem was solved, never port them blindly.
The rules apply from the first Rust file; the Cargo workspace lands after
the architecture study.

## Build idiomatic, compiling, tested code

- **Use proper crates; do not hand-roll** what the pinned set or the family
  provides: the openEHR model, codecs and ITS-REST client (the published
  `openehr-*` crates), the system plumbing (`ferrohealth-config`, `-secret`,
  `-telemetry`, `-health`, `-server`, `-usage-report`), the authorization
  (`ferrohealth-smart`), the console UI (`@ferrohealth/ui`) and the audit
  senders (`ihe-atna`). Add a dependency through
  the root `Cargo.toml [workspace.dependencies]` table (`dep.workspace =
  true`), and verify its version against crates.io or docs.rs the day it is
  added, never from memory. A dependency of a published crate reaches every
  product that pins it, so it is justified against what it brings.
- **Every crate you touch compiles, is clippy-clean with and without
  `--all-features`, and is tested before you move on.**
- **Read the governing specification first** for any plan element, task
  state, rule, guideline construct or CDR exchange (`spec-adherence.md`).

## File and module size

A hand-written Rust file is at most 1000 lines, and a file over 750 lines is
split into a module folder before it grows further. The shape of a split is
a folder `<name>/mod.rs` holding the module doc, the `mod` declarations and
the items every child shares, with one child file per concern. A split never
creates a test file under `src/`, adds no `pub use`, and moves code without
changing behaviour.

Enforced by `scripts/checks/file-length.sh` (CI guard tier): a hard breach
fails, and a breach listed in `scripts/checks/file-length-allow.txt` passes
only while it does not grow. The list only tightens: a listed file that
shrank, fell to 750 lines or under, or is gone passes with a one-line note,
your pull request leaves the list alone, and the `Ratchet tighten` workflow
lowers or removes the entry on `main` (`file-length.sh --update`, which
never raises or adds an entry; `--record --issue N` adds a new breach with
the issue that splits it, FerroHEALTH/FerroPIX#392).

## Code is written once

No specification governs this: our own design (FerroHEALTH/FerroPIX#392, the rule VernumBOEK,
FerroEHR and FerroBRIDGE hold under the same name).

- **Share knowledge and decisions, never text that only looks alike.** Two
  copies that change for the same reason (one business rule, one wire rule,
  one security rule) move to one owner in the same change. Two pieces with
  different reasons to change stay apart, however alike they read.
- **The owner is the module that owns the concern.** Across crates it is the
  crate lower in the layering (a published library crate below the
  `ferrotask-server` binary, a shared types crate for what the server and the
  viewer both read). Within a crate it is the module whose part of the
  domain the code serves. It is never a `util`, `utils`, `helpers` or
  `common` module, whose name says nothing about what it holds, and never a
  function that takes a flag to choose between two behaviours.
- **One copy is fine, two are looked at, three are extracted.**
- **The ratchet measures it.** `scripts/checks/duplication.sh` runs jscpd
  (pinned by version and image digest in `docs/VERSIONS.md`, the
  duplication guard) over `app/*/src/`, `crates/*/src/` and `tools/*/src/`
  in the `duplication` CI job and holds the total of duplicated lines to the
  count in `scripts/checks/duplication.count`. A rise fails and names both
  places of each new block. A fall passes with a one-line note, and your
  pull request leaves the count alone: the `Ratchet tighten` workflow runs
  `--update` on `main` each day and opens one pull request with the lower
  count and `scripts/checks/duplication-baseline.txt`, the guard's own key
  of every counted block (its two paths and the sha256 of the lines at
  each, with no line number). `--update` never raises the count; a rise
  that has to stay is a hand edit of the file in a change that says why.
  Locally the guard takes a `jscpd` on `PATH` of the pinned version, then
  the release binary `scripts/checks/duplication.sh --install` puts under
  `target/tools/`, then the pinned image through docker or podman, so a
  machine with the binary installed starts no container.
- **The threshold is 50 tokens over at least 5 lines**, jscpd's own
  defaults. The scan leaves out the `use` declarations, a file that opens
  with `// @generated`, a root `.gitattributes` marks generated, a file from
  its first column-one `#[cfg(test)]` line on (the inline test module), and
  `tests/`. Raising the threshold drops short blocks that are still code
  written twice, so 50 it is, as across the family.

## No function only forwards to another

No specification governs this: our own design (FerroHEALTH/FerroPIX#403, the rule FerroEHR
adopted, FerroHEALTH/FerroEHR#4663).

- **A function exists because it decides something.** It validates,
  branches, converts, owns a transaction, or names a concept its callers
  need. A function whose body is a single call, with its arguments passed
  through or merely borrowed and at most `.await`, `?`, `Ok(..)`,
  `Some(..)`, `.into()` or an error-only `.map_err` around it, is a
  forwarder. It adds a name and a hop and decides nothing, so its callers
  call the target directly, and internal and crate APIs may break to get
  there. A forwarder that fixes an argument
  (`wire::refuse(Kind::NotFound, NO_SUCH_DOMAIN)`) is still one: its
  callers pass the argument.
- **Three kinds are not forwarders.**
  - The methods of a trait implementation (`Display`, `From`, `Deref` and
    the rest), which the trait requires, and a binary's `main`, which the
    language requires.
  - A `pub` function in a crate's root API that re-exposes a private
    module's function under the crate's own name, kept only where the
    baseline records why.
  - A constructor (`new`, `with_*`, or an associated function that returns
    `Self`) that fixes an argument.

  FerroEHR exempts a function an openEHR specification defines when its doc
  comment cites the defining section; whether FerroTASK takes the same
  exception is decided with the workspace, and until then it does not.
- **The ratchet measures it.** `tools/forwarders` parses every `.rs` file
  under `app/*/src/`, `crates/*/src/` and `tools/*/src/` with `syn`, leaving
  out a file that opens with `// @generated`, anything under `#[cfg(test)]`,
  and `tests/`. It reports a free function or inherent method whose body is
  one call, to a function or to a method of `self`, whose arguments are
  parameters, literals and constants, or references, borrows and clones of
  those. A call that reads a field of `self`, or calls a method of a field
  or a parameter, reaches what the caller cannot, so an accessor is never
  reported; nor are the `#[cfg]` arms of one function.
  `scripts/checks/forwarders.sh` runs it in the `forwarders` CI job and per
  edit through `.claude/hooks/rust_fmt_clippy.sh`, and holds the total to
  `scripts/checks/forwarders.count`. `scripts/checks/forwarders-baseline.txt`
  keys each counted forwarder by its path, owner and target call, with no
  line number, and a key may carry a tab and the reason the forwarder stays.
  A rise fails and names each new forwarder, its target and its place. A
  fall passes with a note, and the `Ratchet tighten` workflow lowers the
  count on `main`, as it does for the duplication ratchet. `--update` never
  raises the count and keeps each reason while its key stands.

## Comments and documentation

The comment and doc-comment discipline lives in **`comments.md`** (RFC 505
plus RFC 1574): line comments only, `// TODO(#NNNN):` / `// NOTE:` as the only
markers, a NOTE as a citation plus one sentence (at most 3 lines), plain `//`
runs at most 8 lines, the summary-line convention for doc comments.

## Default values live in the struct's `Default` impl (RFC 3681 shape)

One `impl Default` per struct, every default value inline, and
container-level `#[serde(default, deny_unknown_fields)]` on a configuration
section. The per-field `#[serde(default = "path")]` form, a zero-argument
`fn default_x()`, and a single-reader `const DEFAULT_X` are all banned: each
puts a field's default somewhere other than its own struct. A `const` with
more than one consumer stays a constant.

## RFC-grounded conventions

| RFC | The rule | Enforcement |
|---|---|---|
| 0505 + 1574 | comment and doc conventions | `comments.md` + `too_long_first_doc_paragraph` |
| 3681 | a field's default lives inline in its `Default` impl | §Default values above |
| 3107 | `#[derive(Default)]` + `#[default]` where the default is a variant | `clippy::derivable_impls` (deny) |
| 0199 / 0344 / 0430 | `as_`/`to_`/`into_` cost conventions, naming | `clippy::wrong_self_convention` |
| 1940 | `#[must_use]` on functions whose result is the point | `clippy::must_use_candidate` (pedantic) |
| 2383 | every suppression carries `reason = "…"` | `clippy::allow_attributes_without_reason` (deny) |
| 1946 | intra-doc links over bare paths | `rustdoc::broken_intra_doc_links` (deny) |
| 0201 | an error carries its cause (`Error::source`) | `#[source]`/`#[from]` on every wrapping variant; review-enforced |

## Type and error conventions

- `thiserror` error enums, `#[non_exhaustive]` where the API will grow; no
  `unwrap`/`expect` outside `#[cfg(test)]`; `todo!()` and `unimplemented!()`
  are banned. An error a caller branches on is a variant, never a substring.
- A refusal from the CDR is a typed error carrying the ITS-REST status and
  body, never a string built at the call site and never an empty result.
- An id from the openEHR side (an EHR id, a composition version id) and an
  id of FerroTASK's own (a work plan, a task) are distinct newtypes. Clinical
  data never reaches a log or a `Debug` rendering; every type that holds it
  hand-writes a `Debug` that redacts.
- Model closed sets as Rust `enum`s (a task's lifecycle state, a plan
  event, a guideline rule outcome), with the specification's names.
- **No `use X as Y` import renaming.** Fix the name at its definition, or
  qualify one at the use site. (A trait import as `use Trait as _;` is not a
  rename.) `scripts/checks/renaming-import.sh` refuses one in the guards job.
- `std::sync::LazyLock` for statics. Edition 2024, resolver 3, `cargo fmt`
  clean.
- Suppressions are `#[expect(lint, reason = "…")]` scoped to the smallest
  item (`reliability.md`).

## HTTP statuses are compared as types

An HTTP status is a `StatusCode`, and it is compared as one, never as a
number. Rendering the number stays legal.

## Documentation (`missing_docs` is enforced workspace-wide)

Every public item carries a doc comment; intra-doc links resolve in the scope
of the module where the item is defined; literal square brackets are escaped.

## Edition-2024 standing guidance

- `if let` scrutinee temporaries drop before `else` (`reliability.md`).
- RPIT captures every in-scope lifetime and type parameter by default; say
  `use<…>` when a returned `impl Trait` must not.
- `Future` and `IntoFuture` are in the prelude.

## Naming

A name says what the thing is in its domain. Specification-defined things
keep the specification's names verbatim (the Task Planning and GDL2 class
and attribute names, mapped to Rust case only); a configuration key follows the family's shape
(`timeout_seconds`, `password_file`). Modules are named for their
contents.

## No Python, anywhere

The tooling languages are bash and Rust. Python is banned in scripts and
embedded in shell; reach for `jq`, `awk`, `sed`, `grep`, or a Rust tool.

## What not to do

- Do not scaffold a crate or a module before its issue is filed and the
  architecture of record says where it goes.
- Do not write a second openEHR model, ITS-REST client or AQL parser: the
  published `openehr-*` crates are the model.
- Do not store a clinical record in FerroTASK: the record stays in the CDR.
  Where plan and task state live is the architecture study's decision.
