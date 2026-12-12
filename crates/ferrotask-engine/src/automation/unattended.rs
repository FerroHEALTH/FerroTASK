// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Whether an output of a CDS 3.0.0 decision module may act without a
//! person.
//!
//! CDS 3.0.0 draft master03, "Automation ceiling and action classes", "What
//! authorises an unattended act", with the automation refusals of master13.
//!
//! [`judge`] checks one output of one evaluation against the module's and
//! the deployment's ceilings and the grants the deployment holds, in the
//! order master13's table lists the codes, and returns the grant that
//! authorises the act or the first refusal. It acts on nothing: the
//! caller commits or applies, or sends the output to a person.

use openehr_cds::draft::cds_3_0::module::art9_ground::Art9Ground;
use openehr_cds::draft::cds_3_0::module::art22_ground::Art22Ground;
use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use openehr_cds::draft::cds_3_0::module::automation_grant::AutomationGrant;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;

/// An automation refusal of master13: the act is refused and the output
/// goes to a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, thiserror::Error)]
pub enum AutomationRefusal {
    /// `A-KIND`: not a `score` output committed or a `worklist_priority`
    /// output applied; every action and card.
    #[error("A-KIND: only a score or worklist priority output acts without a person")]
    Kind,
    /// `A-CEILING`: the module's or the deployment's ceiling is `proposal`.
    #[error("A-CEILING: the module's or the deployment's ceiling is proposal")]
    Ceiling,
    /// `A-NO-GRANT`: no grant the deployment holds names the output.
    #[error("A-NO-GRANT: no grant names the output")]
    NoGrant,
    /// `A-GRANT-BINDING`: the grant's module identifier, module digest or
    /// template digests differ from the module as loaded.
    #[error("A-GRANT-BINDING: the grant is bound to another module or template")]
    GrantBinding,
    /// `A-GRANT-WITHDRAWN`: the grant is withdrawn.
    #[error("A-GRANT-WITHDRAWN: the grant is withdrawn")]
    GrantWithdrawn,
    /// `A-GRANT-BASIS`: the grant lacks an approver, a GDPR ground or a
    /// reference, or its approver is an author or the deployer.
    #[error("A-GRANT-BASIS: the grant lacks its basis or its approver is not independent")]
    GrantBasis,
    /// `A-VALUE`: the output's value is absent or unknown, or a
    /// `worklist_priority` value names no `task priority` code.
    #[error("A-VALUE: the output's value is absent, unknown or no task priority")]
    Value,
    /// `A-INPUTS`: an input or data requirement was absent or unknown in
    /// the evaluation.
    #[error("A-INPUTS: an input or data requirement was not read present")]
    Inputs,
}

impl AutomationRefusal {
    /// Returns the refusal code of master13.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Kind => "A-KIND",
            Self::Ceiling => "A-CEILING",
            Self::NoGrant => "A-NO-GRANT",
            Self::GrantBinding => "A-GRANT-BINDING",
            Self::GrantWithdrawn => "A-GRANT-WITHDRAWN",
            Self::GrantBasis => "A-GRANT-BASIS",
            Self::Value => "A-VALUE",
            Self::Inputs => "A-INPUTS",
        }
    }
}

/// The module as loaded, as a grant is bound to it.
#[derive(Debug, Clone, Copy)]
pub struct Module<'a> {
    /// Its complete identifier.
    pub id: &'a ModuleId,
    /// Its content digest under each algorithm the engine computes.
    pub digests: &'a [ContentDigest],
    /// The digest of each operational template pin of its manifest, `None`
    /// for a pin that states none.
    pub template_pins: &'a [Option<ContentDigest>],
    /// Its `automation_ceiling`.
    pub ceiling: &'a AutomationCeiling,
    /// The authors its `description` names.
    pub authors: &'a [String],
}

/// What the deployment holds for the module.
#[derive(Debug, Clone, Copy)]
pub struct Deployment<'a> {
    /// The deployment's ceiling for the module.
    pub ceiling: &'a AutomationCeiling,
    /// The person who deployed the module, when one is recorded.
    pub deployer: Option<&'a str>,
    /// The grants it holds.
    pub grants: &'a [AutomationGrant],
}

/// One output of one evaluation that might act without a person.
#[derive(Debug, Clone, Copy)]
pub struct Act<'a> {
    /// The output's name.
    pub output: &'a str,
    /// Its action class.
    pub class: &'a ActionClass,
    /// The state of its value in the evaluation.
    pub value: &'a ValueState,
    /// Whether every input and every data requirement was read present and
    /// none unknown in the evaluation.
    pub inputs_present: bool,
}

/// Whether `grant` is bound to `module` as loaded: its identifier, its
/// content digest and the digest of every operational template pin.
fn bound(grant: &AutomationGrant, module: &Module<'_>) -> bool {
    let mut pinned = Vec::with_capacity(module.template_pins.len());
    for pin in module.template_pins {
        match pin {
            Some(digest) => pinned.push((digest.algorithm.as_str(), digest.value.as_str())),
            // NOTE: CDS draft master03: a grant binds the digest of every template pin, so a pin without one binds no grant.
            None => return false,
        }
    }
    let mut granted: Vec<(&str, &str)> = grant
        .template_digests
        .iter()
        .flatten()
        .map(|digest| (digest.algorithm.as_str(), digest.value.as_str()))
        .collect();
    pinned.sort_unstable();
    granted.sort_unstable();
    grant.module.value == module.id.value
        && module.digests.contains(&grant.module_digest)
        && pinned == granted
}

/// Whether `grant` records its basis and an independent approver.
fn based(grant: &AutomationGrant, module: &Module<'_>, deployment: &Deployment<'_>) -> bool {
    let approver = grant.approver.trim();
    !approver.is_empty()
        && !matches!(grant.art22_ground, Art22Ground::Other(_))
        && !matches!(grant.art9_ground, Art9Ground::Other(_))
        && !grant.measures_reference.trim().is_empty()
        && !grant.impact_assessment_reference.trim().is_empty()
        && !module
            .authors
            .iter()
            .any(|author| author.trim() == approver)
        && deployment
            .deployer
            .is_none_or(|deployer| deployer.trim() != approver)
}

/// Judges whether `act` may run without a person, returning the grant that
/// authorises it.
///
/// # Errors
///
/// Returns the first [`AutomationRefusal`] in master13's order. Of several
/// grants naming the output, the act runs under the first that passes
/// every grant check, and is refused with the furthest check any of them
/// reached.
pub fn judge<'g>(
    module: &Module<'_>,
    deployment: &Deployment<'g>,
    act: &Act<'_>,
) -> Result<&'g AutomationGrant, AutomationRefusal> {
    if !matches!(
        act.class,
        ActionClass::Score | ActionClass::WorklistPriority
    ) {
        return Err(AutomationRefusal::Kind);
    }
    if *module.ceiling != AutomationCeiling::UnattendedDerived
        || *deployment.ceiling != AutomationCeiling::UnattendedDerived
    {
        return Err(AutomationRefusal::Ceiling);
    }
    let naming: Vec<&AutomationGrant> = deployment
        .grants
        .iter()
        .filter(|grant| grant.outputs.iter().any(|name| name == act.output))
        .collect();
    if naming.is_empty() {
        return Err(AutomationRefusal::NoGrant);
    }
    let mut furthest = AutomationRefusal::GrantBinding;
    let mut authorising = None;
    for grant in naming {
        let reached = if !bound(grant, module) {
            AutomationRefusal::GrantBinding
        } else if grant.withdrawn.is_some() {
            AutomationRefusal::GrantWithdrawn
        } else if !based(grant, module, deployment) {
            AutomationRefusal::GrantBasis
        } else {
            authorising = Some(grant);
            break;
        };
        furthest = furthest.max(reached);
    }
    let grant = authorising.ok_or(furthest)?;
    if *act.value != ValueState::Present {
        return Err(AutomationRefusal::Value);
    }
    if !act.inputs_present {
        return Err(AutomationRefusal::Inputs);
    }
    Ok(grant)
}
