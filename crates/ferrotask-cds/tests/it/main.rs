// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The loader's integration suite: the CDS 3.0.0 draft's example module
//! loads, every load refusal code of master13 refuses its case with the
//! pointer of the member it concerns, imports resolve only to pinned
//! versions, a published module's digest and signatures are checked under
//! the deployment's keys, and a deployment is checked again.
//!
//! The modules carry `#[cfg(test)]`, which an integration test always has, so
//! the test-scoped relaxations of `clippy.toml` reach their helpers too.

#[cfg(test)]
mod conformance;
#[cfg(test)]
mod deployment;
#[cfg(test)]
mod evaluation;
#[cfg(test)]
mod fixture;
#[cfg(test)]
mod imports;
#[cfg(test)]
mod loaded;
#[cfg(test)]
mod refusals;
#[cfg(test)]
mod semantics;
#[cfg(test)]
mod signatures;
