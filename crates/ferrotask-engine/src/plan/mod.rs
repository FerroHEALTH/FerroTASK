// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Task Planning materialisation and activation (TP §8.1,
//! `docs/architecture.md` section 7.2).
//!
//! [`instance`] carries a plan instance through materialisation, activation
//! and window advance, and [`claim`] holds the principal performers' claims
//! activation and the window wait for. [`window`] is the runtime window, [`timeline`] turns a
//! `TIMELINE_MOMENT` into an instant, and [`repeat`] decides how far a
//! `TASK_REPEAT` section is unrolled.

pub mod claim;
pub mod instance;
mod node;
mod opening;
pub mod repeat;
pub mod timeline;
pub mod window;
