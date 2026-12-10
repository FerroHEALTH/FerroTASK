// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Task Planning crate's integration suite: FerroTASK's own TP cases
//! read onto the `openehr-proc` model, every unknown member refused with its
//! pointer, the materialised model, and the diff test of the patched class
//! tables against the BMM and the generated model.
//!
//! The modules carry `#[cfg(test)]`, which an integration test always has, so
//! the test-scoped relaxations of `clippy.toml` reach their helpers too.

#[cfg(test)]
mod depth;
#[cfg(test)]
mod diff;
#[cfg(test)]
mod materialised;
#[cfg(test)]
mod read;
