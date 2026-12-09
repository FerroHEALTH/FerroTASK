<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Testing discipline

Test discipline is non-negotiable (a standing hard rule; see `CLAUDE.md`). It
applies to every crate.

## The hard rule

- **Never** silently weaken, skip, or delete an existing test to make a build
  pass.
- **Never** edit a test to route around a bug it exposes. If a test fails and
  the fix is unclear, leave it failing and record a `// TODO(#NNNN):` naming
  its issue.
- A conformance test asserts the specification: cite the section it encodes
  (the Task Planning, Decision Language or GDL2 section, the ITS-REST
  endpoint), and never adjust an expectation to match a defect. A difference
  between a published example and the specification is settled on the
  tracker, never by editing the test.

## Tooling

- **Runner:** `cargo-nextest` (`cargo nextest run --workspace`, with and
  without `--all-features`).
- **Upstreams:** every system FerroTASK calls (the openEHR CDR, an
  authorization server, an Audit Record Repository) is a `wiremock` stub in
  unit and integration tests. No test reaches the network.
- **The store:** tests run against the real store engine, never a mock of
  it; an end-to-end lane behind its own gate starts the pinned containers.
- **No clinical value in a log:** a case that logs asserts the absence of
  every clinical value the log must not carry.

## Coverage is a mandate, not just pass rate

- Every task lifecycle transition the Task Planning specification defines,
  and every transition it refuses, is its own case with its asserted state.
- Every GDL2 and Decision Language construct FerroTASK evaluates has a case
  per outcome, including the refusal of a malformed guideline or rule.
- Every CDR exchange has its success case and a case per refusal status,
  each asserting the typed error and the absence of a default value.
- **Coverage only ratchets up.** Cases are added, never removed to go green.
- **One behaviour per case.**

## Where tests live

Unit tests live beside the code they test (`#[cfg(test)] mod tests`); a test
that drives the public API lives in the crate's one integration binary,
`tests/it/main.rs` plus one `mod` per topic. Dedicated test files under `src/`
are banned.

## Test shapes

- `Result`-returning tests where plumbing can fail; assertions carry a
  message where the values alone do not say what failed.
- Doctests are copy-paste templates, never `ignore`; `no_run` for an
  example that would open a socket.

## No patient data, no credential, ever

Every name, birth date, address, identifier and clinical value the tests show
is invented for them, and every key is generated when the case runs. A real national identifier never enters the
tree, not even a published test number, unless its issuer publishes it as a
test value and the fixture cites that publication.
