// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The cost of the first page of 20 of the execution listing, at 200
//! executions and at 50,000: the statements the application's role runs,
//! counted by `pg_stat_statements`, and the heap allocations of the whole
//! process, counted by `dhat`, stay the same, and the read walks the
//! listing index. A binary of its own, with this one case, because the
//! allocator counts every thread of the process. No specification governs
//! it: our own design. The case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.
//!
//! The modules carry `#[cfg(test)]`, as in `tests/it`, so the test-scoped
//! relaxations of `clippy.toml` reach them.

#[global_allocator]
static ALLOCATOR: dhat::Alloc = dhat::Alloc;

#[cfg(test)]
mod case;
#[cfg(test)]
#[path = "../it/support.rs"]
#[expect(
    dead_code,
    reason = "the shared support module serves every case of tests/it, and this binary uses a few"
)]
mod support;
