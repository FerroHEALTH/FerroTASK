// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The cost of activating an execution of one parallel group of 16 and of
//! 64 tasks, of a commence and a finish of one of the 64, and of a
//! worklist page of 20 of them: the statements the application's role
//! runs, counted by `pg_stat_statements`, and the heap allocations of the
//! whole process, counted by `dhat`. Each stays under a bound at 64 tasks
//! and the activation grows about linearly with the task count, so a clone
//! of the plan or of the record set per task shows up as a failure. Sealing
//! and opening a record allocate only their output. A binary of its own,
//! because the allocator counts every thread of the process. No
//! specification governs it: our own design. The case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.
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
