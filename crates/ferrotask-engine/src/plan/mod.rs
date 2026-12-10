// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Task Planning materialisation and activation (TP §8.1,
//! `docs/architecture.md` section 7.2).
//!
//! [`instance`] carries a plan instance through materialisation, activation
//! and window advance. [`window`] is the runtime window, [`timeline`] turns a
//! `TIMELINE_MOMENT` into an instant, and [`repeat`] decides how far a
//! `TASK_REPEAT` section is unrolled.

pub mod instance;
mod node;
pub mod repeat;
pub mod timeline;
pub mod window;
