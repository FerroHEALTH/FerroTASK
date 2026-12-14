// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The heap cost of one commit attempt's request body, counted by `dhat`: a
//! commit point's stored composition read as JSON, the commit the attempt
//! makes of it, and the contribution the adapter writes (#891). A binary of
//! its own, with this one case, because the allocator counts every thread of
//! the process. No specification governs it: our own design.
//!
//! The modules carry `#[cfg(test)]`, as in `tests/it`, so the test-scoped
//! relaxations of `clippy.toml` reach them.

#[global_allocator]
static ALLOCATOR: dhat::Alloc = dhat::Alloc;

#[cfg(test)]
mod case;
