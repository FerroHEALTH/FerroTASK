// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The heap allocations of sealing and opening one record, counted by
//! `dhat`: each makes only its output. A binary of its own, with this one
//! test, because the allocator counts every thread of the process; each
//! operation is measured several times and its fewest allocations count,
//! since a thread outside the test can only add some. No
//! specification governs it: our own design.
//!
//! The module carries `#[cfg(test)]`, as in `tests/it`, so the test-scoped
//! relaxations of `clippy.toml` reach it.

#[global_allocator]
static ALLOCATOR: dhat::Alloc = dhat::Alloc;

#[cfg(test)]
mod seal;
