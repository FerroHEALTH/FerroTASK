// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The FerroTASK engine core.
//!
//! The core does no I/O and reads no clock of its own: every source of time
//! and data is a port the caller injects. [`clock`] is the clock port.
//!
//! This crate is planned to hold the GDL2 evaluator, the Task Planning
//! materialiser and executor, the transition table, the automation policy,
//! decision records as values, and the port traits for the CDR and the
//! terminology server; each joins with the issue that builds it. It depends
//! on no async runtime, database client or HTTP crate.

pub mod clock;
