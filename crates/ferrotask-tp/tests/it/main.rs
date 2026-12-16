// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The loader's integration suite: the PROC 2.0.0 draft's worked example
//! reads and loads, the reader refuses what the class model does not define
//! with its JSON pointer, each definition rule D1 to D5 refuses its
//! violation naming the rule, and a loaded version is immutable and keyed
//! by its content hash (D8), a `WORK_PLAN` template loads, validates
//! against the PROC 2.0.0 class table and compiles to an OPT2, and
//! FerroTASK's conformance cases hold to their pass list, and every worked
//! example beside the drafts reads through the generated classes.
//!
//! The modules carry `#[cfg(test)]`, which an integration test always has, so
//! the test-scoped relaxations of `clippy.toml` reach their helpers too.

#[cfg(test)]
mod conformance;
#[cfg(test)]
mod decide;
#[cfg(test)]
mod examples;
#[cfg(test)]
mod library;
#[cfg(test)]
mod read;
#[cfg(test)]
mod rules;
#[cfg(test)]
mod signatures;
#[cfg(test)]
mod support;
#[cfg(test)]
mod template;
