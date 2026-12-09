// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The FerroTASK engine core.
//!
//! This crate is planned to hold the core with no I/O: the GDL2 evaluator, the
//! Task Planning materialiser and executor, the transition table, the
//! automation policy, decision records as values, and the port traits for the
//! CDR, the terminology server and the clock. It is empty until the issues
//! that build those parts land, and it depends on no async runtime, database
//! client or HTTP crate.

/// A deliberate `clippy::integer_division` warning that proves the lane fails.
#[must_use]
pub fn deliberate_warning(a: u32) -> u32 {
    a / 2
}
