// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Task Planning for FerroTASK: work plan definitions read onto
//! `openehr-proc`'s generated model, and the materialised runtime model
//! (`docs/architecture.md` sections 4.1 and 4.3).
//!
//! [`read`] reads a work plan definition from openEHR canonical JSON onto
//! the PROC Release-1.7.0 classes `openehr-proc` generates, and refuses
//! every member the model does not define with its JSON pointer.
//! [`materialised`] holds FerroTASK's own runtime model of a materialised
//! plan, which TP §9.1 leaves non-normative.

pub mod depth;
pub mod materialised;
pub mod read;
