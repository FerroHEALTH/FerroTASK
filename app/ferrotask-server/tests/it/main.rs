// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The server's integration suite: the configuration's refusals, the
//! `ferrotask` binary served, probed and stopped, the decision record's
//! snapshot report and digest keys, the terminology adapter
//! against a stubbed terminology server, the post-quantum key exchange,
//! and, behind
//! `FERROTASK_E2E=1`, `migrate` and `serve` against PostgreSQL 19.
//!
//! The modules carry `#[cfg(test)]`, which an integration test always has, so
//! the test-scoped relaxations of `clippy.toml` reach their helpers too.

#[cfg(test)]
mod config;
#[cfg(test)]
mod decision;
#[cfg(test)]
mod e2e;
#[cfg(test)]
mod post_quantum;
#[cfg(test)]
mod run;
#[cfg(test)]
mod support;
#[cfg(test)]
mod terminology;
