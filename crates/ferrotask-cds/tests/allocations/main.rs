// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The heap allocations one evaluation of each example module makes,
//! counted by `dhat` and held under a ceiling (#889), so a conversion that
//! comes back fails here on every change to the crate. A binary of its own,
//! because the allocator counts every thread of the process. No
//! specification governs it: our own design.
//!
//! The module carries `#[cfg(test)]`, as in `tests/it`, so the test-scoped
//! relaxations of `clippy.toml` reach it.

#[global_allocator]
static ALLOCATOR: dhat::Alloc = dhat::Alloc;

#[cfg(test)]
mod ceiling;
