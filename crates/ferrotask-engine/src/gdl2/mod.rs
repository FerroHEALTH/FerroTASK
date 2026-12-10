// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! GDL2 in the engine.
//!
//! [`compile`] turns a guideline the reader read onto `openehr-cds`'s
//! generated model into an immutable [`program::Program`], once at load
//! (`docs/architecture.md` section 6.8), over the RM [`types`] its binding
//! paths resolve to.

pub mod compile;
pub mod evaluate;
pub mod program;
pub mod set;
pub mod types;
