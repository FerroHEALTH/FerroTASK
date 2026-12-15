// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The base paths the server mounts its two APIs under and the console
//! calls them at (`docs/architecture.md` sections 11.1 and 12).
//!
//! No specification governs the operator API's path; the REST API's is the
//! ITS-REST base FerroTASK serves the drafts' bindings under. Our own
//! design.

/// The REST API of the drafts' bindings, settings, change requests and
/// halts included.
pub const REST: &str = "/ferrotask/rest/openehr/v1";

/// The operator API, the reads of running instances.
pub const OPERATOR: &str = "/ferrotask/operator/v1";
