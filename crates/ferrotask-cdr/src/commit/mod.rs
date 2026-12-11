// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Commit points (`docs/architecture.md` section 9.4).
//!
//! The deterministic key in `ENTRY.workflow_id` ([`key`]), the composition built through the
//! customer's Web Template and checked before it is sent ([`compose`]), and
//! one attempt that adopts what the CDR holds under the key or writes once
//! ([`point`]), and the executions a restore lost, read from the keys
//! committed since the restore point ([`lost`]).

pub mod compose;
pub mod key;
pub mod lost;
pub mod point;
