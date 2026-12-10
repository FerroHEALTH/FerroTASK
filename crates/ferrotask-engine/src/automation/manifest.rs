// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The upload manifest: the action class the uploader declares for each
//! output, which neither GDL2 nor TP carries (`docs/architecture.md`
//! section 10.1). No specification governs this: our own design.

use std::collections::BTreeMap;

use crate::automation::load::WorklistTarget;

/// What the uploader declares for one output.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredOutput {
    /// The action class, as written; the load refuses a name outside the
    /// closed list.
    pub class: String,
    /// For a `worklist_priority` output, the worklist items it targets.
    #[serde(default)]
    pub targets: Vec<WorklistTarget>,
}

/// The upload manifest of one artefact.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The declaration of each output, by output id.
    pub outputs: BTreeMap<String, DeclaredOutput>,
}
