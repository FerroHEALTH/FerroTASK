// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a load reads besides the module.
//!
//! A load reads the keys the deployment trusts, the templates the CDR serves
//! and the Task Planning definitions loaded; a deployment is checked again
//! (CDS 3.0.0 draft, master13, Load refusals: "Checks marked deployment run
//! again when a deployment sets parameter values").

use std::collections::BTreeMap;

use ferrotask_tp::source::DefinitionSource;
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;

use crate::artefact::ArtefactSource;
use crate::trust::Keyring;

/// The sources one load reads.
#[derive(Clone, Copy)]
pub struct LoadContext<'a> {
    /// The keys the deployment trusts, by signer namespace.
    pub keyring: &'a Keyring,
    /// The templates the CDR serves, and the archetypes they hold.
    pub artefacts: &'a dyn ArtefactSource,
    /// The loaded Task Planning definitions a `plan_activation` names.
    pub definitions: &'a dyn DefinitionSource,
}

impl std::fmt::Debug for LoadContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadContext")
            .field("keyring", self.keyring)
            .finish_non_exhaustive()
    }
}

/// A deployment of a loaded module (master03, Automation ceiling and action
/// classes; master13, `L-PARAM`, `L-TABLE-OVERLAP`, `L-TABLE-INCOMPLETE`,
/// `L-CEILING` and `L-DEPRECATED`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deployment {
    /// The deployment's ceiling for the module, `proposal` unless set.
    pub ceiling: AutomationCeiling,
    /// The parameter values the deployment sets, each an EL literal, by name.
    pub parameters: BTreeMap<String, String>,
    /// Whether this deploys the module anew, rather than keeping an existing
    /// deployment.
    pub new: bool,
}

impl Default for Deployment {
    fn default() -> Self {
        Self {
            ceiling: AutomationCeiling::Proposal,
            parameters: BTreeMap::new(),
            new: true,
        }
    }
}
