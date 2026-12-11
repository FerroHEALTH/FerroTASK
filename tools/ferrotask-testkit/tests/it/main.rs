// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The testkit's integration suite: no shipped crate links the testkit,
//! every image is pinned in the matrix, the clock sidecars fix each corpus
//! case's instant, the fixture CDR answers the CDR port from files, the seeded CDR's
//! documents read as the RM they state, and the containers start behind
//! `FERROTASK_E2E`.
//!
//! The modules carry `#[cfg(test)]`, which an integration test always has, so
//! the test-scoped relaxations of `clippy.toml` reach their helpers too.

#[cfg(test)]
mod boundary;
#[cfg(test)]
mod cdr;
#[cfg(test)]
mod clock;
#[cfg(test)]
mod e2e;
#[cfg(test)]
mod pins;
#[cfg(test)]
mod seed;
