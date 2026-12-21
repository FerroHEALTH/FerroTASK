// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The typed view models every page's props are built from.
//!
//! A page's props reach the browser, so each view model names exactly what
//! its page shows and nothing the server sent beside it: no token, no
//! patient identifier, no clinical value and no error body
//! (`docs/architecture.md` section 12). No specification governs the
//! shape: our own design.

pub mod definition;
pub mod definitions;
pub mod execution;
pub mod executions;
pub mod operator;
pub mod overview;
pub mod page_size;
pub mod part;
pub mod queues;
