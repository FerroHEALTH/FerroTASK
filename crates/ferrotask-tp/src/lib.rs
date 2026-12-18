// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Task Planning definitions of FerroHEALTH's PROC 2.0.0 draft
//! (`docs/drafts/proc/openehr_proc.adoc`), read onto `openehr-proc`'s
//! generated model and held to the draft's definition rules.
//!
//! [`read`] reads a `WORK_PLAN` or `TASK_DEFINITION` from its canonical JSON
//! (the draft's "Serialisation") onto
//! `openehr_proc::draft::proc_2_0`, refusing every member the model does not
//! define with its JSON pointer. [`id`] reads a `DEFINITION_ID` and a CDS
//! `MODULE_ID` by their grammars. [`rules`] checks a read definition against
//! the definition rules of the draft's Conformance chapter, D1 to D5, each
//! refusal naming its rule and the JSON pointer of the member at fault,
//! with the definitions, modules and expression check it needs reached
//! through the ports of [`source`]. [`library`] is the loaded set, where a
//! definition version is immutable and keyed by its content hash (D8).
//! [`template`] loads the ADL2 archetypes and templates that constrain
//! definitions, validated against the RM extended by the draft's class
//! table and compiled to OPT2s through `openehr-adl`. [`signature`] is the
//! port a published definition's signatures are verified through.
//! [`terminology_code`] reads and checks the one JSON form of a
//! `Terminology_code` that both drafts share. [`priority`] is the set of task
//! priority codes the loader admits and the engine ranks.

pub mod canonical;
pub mod depth;
pub mod derived;
pub mod id;
pub mod library;
pub mod priority;
pub mod read;
pub mod refusal;
pub mod rules;
pub mod signature;
pub mod source;
pub mod template;
pub mod terminology_code;
