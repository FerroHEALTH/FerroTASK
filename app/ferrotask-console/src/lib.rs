// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The FerroTASK console: the operator console, a Laravel for Rust app whose
//! pages are Inertia React pages over FerroTASK's operator API and REST API
//! (`docs/architecture.md` section 12).
//!
//! The console keeps no clinical record and no database. It holds the
//! operator's session and tokens in its own process (`ferrohealth-session`),
//! calls the server with the operator's own token ([`ferrotask`]), and hands
//! each page only what a typed view model lets through ([`views`]), which
//! never holds a patient's identity or a clinical value.

pub mod about;
pub mod config;
pub mod console;
pub mod ferrotask;
pub mod healthcheck;
pub mod http;
pub mod log;
pub mod preferences;
pub mod routes;
pub mod sign_in;
pub mod testing;
pub mod views;
