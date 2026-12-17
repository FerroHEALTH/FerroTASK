// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The FerroTASK operator console of `docs/architecture.md` section 12.
//!
//! Every page is one document drawn whole on the server from FerroUI's
//! components, with no script, component or icon of the console's own
//! (FerroUI `docs/consoles.md`). The console reads the operator API and the
//! REST API's settings and halt routes with the signed-in operator's own
//! access token, and it shows no patient name, identifier, EHR id or
//! clinical value. No specification governs the console: our own design.

#![doc(test(attr(deny(warnings))))]

pub mod app;
pub mod authoring;
pub mod cli;
pub mod client;
pub mod command;
pub mod config;
pub mod locale;
pub mod pages;
pub mod paths;
pub mod preferences;
pub mod server;
