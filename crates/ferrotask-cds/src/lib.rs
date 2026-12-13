// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS 3.0.0 decision module loader of FerroTASK
//! (`docs/drafts/cds/openehr_cds.adoc`).
//!
//! [`set::ModuleSet::load`] reads a module's JSON form (master12) onto the
//! generated `openehr-cds` draft model and runs every load check of master13,
//! reporting each failing check with its code and JSON pointer
//! ([`refusal`]). A loaded module ([`set::LoadedModule`]) keeps its canonical
//! bytes ([`canonical`]), its resolved imports and every expression as
//! typed at load, so an evaluation reads it as it is. The loader does no
//! I/O: the trusted keys ([`trust`]), the templates the CDR served
//! ([`artefact`]) and the Task Planning definitions come in a
//! [`load::LoadContext`]. [`evaluate`] evaluates a loaded module for one
//! subject at one instant into its `EVALUATION_RESULT` (master10), and
//! [`suite`] runs the module's own test suites (master11), and [`render`]
//! renders the emitted cards as CDS Hooks cards (master09). [`service`] is
//! master10's evaluation service over a caller's CDR port, and
//! [`priority`] reads the `task priority` code a `worklist_priority`
//! output names.

pub mod artefact;
pub mod canonical;
mod card_text;
pub mod cell;
mod check;
pub mod evaluate;
pub mod lifecycle;
pub mod load;
pub mod priority;
mod read;
pub mod refusal;
pub mod render;
pub mod service;
pub mod set;
pub mod suite;
pub mod trust;
