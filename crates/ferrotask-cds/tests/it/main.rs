// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The loader's integration suite: the CDS 3.0.0 draft's example module
//! loads, every load refusal code of master13 refuses its case with the
//! pointer of the member it concerns, imports resolve only to pinned
//! versions, a published module's digest and signatures are checked under
//! the deployment's keys, a deployment is checked again, and the worked
//! `sepsis_screen` module loads under its key and fits the worked plan.
//!
//! The modules carry `#[cfg(test)]`, which an integration test always has, so
//! the test-scoped relaxations of `clippy.toml` reach their helpers too.

#[cfg(test)]
mod candidates;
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
mod moved;
#[cfg(test)]
mod one_form;
#[cfg(test)]
mod refusals;
#[cfg(test)]
mod render;
#[cfg(test)]
mod semantics;
#[cfg(test)]
mod service;
#[cfg(test)]
mod signatures;
#[cfg(test)]
mod test_report;
#[cfg(test)]
mod unattended;
#[cfg(test)]
mod worked_pair;
