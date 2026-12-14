// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Whether an output of a CDS 3.0.0 decision module may act without a
//! person.
//!
//! CDS 3.0.0 draft master03, "What authorises an unattended act", with the
//! automation refusals of master13. [`judge`] checks one output of one
//! evaluation against the module's and the implementation's ceilings and
//! the authorisations the implementation holds, in the order master13's
//! table lists the codes, and returns the authorisation that covers the
//! act or the first refusal. It acts on nothing: the caller commits, or
//! sends the output to a person. How an authorisation is given is the
//! implementation's policy ([`crate::governance`]).

use openehr_cds::draft::cds_3_0::module::automation_ceiling::AutomationCeiling;
use openehr_cds::draft::cds_3_0::module::content_digest::ContentDigest;
use openehr_cds::draft::cds_3_0::module::module_id::ModuleId;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;

/// An automation refusal of master13: the act is refused and the output
/// goes to a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, thiserror::Error)]
pub enum CoreRefusal {
    /// `A-KIND`: anything other than committing a `score` output.
    #[error("A-KIND: only a score output acts without a person")]
    Kind,
    /// `A-NOT-AUTHORISED`: no authorisation covers the output, or the one
    /// that does is bound to another module or template.
    #[error("A-NOT-AUTHORISED: no authorisation covers the output for the module as loaded")]
    NotAuthorised,
    /// `A-CEILING`: the module's or the implementation's ceiling is
    /// `proposal`.
    #[error("A-CEILING: the module's or the implementation's ceiling is proposal")]
    Ceiling,
    /// `A-VALUE`: the output's value is absent or unknown.
    #[error("A-VALUE: the output's value is absent or unknown")]
    Value,
    /// `A-INPUTS`: an input or data requirement was not read present.
    #[error("A-INPUTS: an input or data requirement was not read present")]
    Inputs,
}

impl CoreRefusal {
    /// Returns the refusal code of master13.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Kind => "A-KIND",
            Self::NotAuthorised => "A-NOT-AUTHORISED",
            Self::Ceiling => "A-CEILING",
            Self::Value => "A-VALUE",
            Self::Inputs => "A-INPUTS",
        }
    }
}

/// An authorisation of the implementation: the outputs it covers and the
/// module and templates it is bound to (master03).
#[derive(Debug, Clone, Copy)]
pub struct Authorisation<'a> {
    /// The names of the outputs it covers.
    pub outputs: &'a [String],
    /// The complete identifier of the module.
    pub module: &'a ModuleId,
    /// The module's content digest.
    pub module_digest: &'a ContentDigest,
    /// The digest of every operational template pin of the module.
    pub template_digests: &'a [ContentDigest],
}

/// The module as loaded, as an authorisation is bound to it.
#[derive(Debug, Clone, Copy)]
pub struct Module<'a> {
    /// Its complete identifier.
    pub id: &'a ModuleId,
    /// Its content digest under each algorithm the engine computes.
    pub digests: &'a [ContentDigest],
    /// The digest of each operational template pin of its manifest, `None`
    /// for a pin that states none.
    pub template_pins: &'a [Option<ContentDigest>],
    /// Its `automation_ceiling`; absent is `proposal`.
    pub ceiling: Option<&'a AutomationCeiling>,
}

/// One output of one evaluation that might act without a person.
#[derive(Debug, Clone, Copy)]
pub struct Act<'a> {
    /// The output's name.
    pub output: &'a str,
    /// Its action class; absent is `observation_note`.
    pub class: Option<&'a ActionClass>,
    /// The state of its value in the evaluation.
    pub value: &'a ValueState,
    /// Whether every input and every data requirement was read present and
    /// none unknown in the evaluation.
    pub inputs_present: bool,
}

/// Whether `authorisation` is bound to `module` as loaded: its identifier,
/// its content digest and the digest of every operational template pin.
#[must_use]
pub fn bound(authorisation: &Authorisation<'_>, module: &Module<'_>) -> bool {
    let mut pinned = Vec::with_capacity(module.template_pins.len());
    for pin in module.template_pins {
        match pin {
            Some(digest) => pinned.push((digest.algorithm.as_str(), digest.value.as_str())),
            // NOTE: CDS draft master03: an authorisation binds the digest of every template pin, so a pin without one binds none.
            None => return false,
        }
    }
    let mut granted: Vec<(&str, &str)> = authorisation
        .template_digests
        .iter()
        .map(|digest| (digest.algorithm.as_str(), digest.value.as_str()))
        .collect();
    pinned.sort_unstable();
    granted.sort_unstable();
    authorisation.module.value == module.id.value
        && module.digests.contains(authorisation.module_digest)
        && pinned == granted
}

/// Judges whether `act` may run without a person under the
/// implementation's ceiling `ceiling` (absent: `proposal`) and its
/// `authorisations`, returning the one that covers it.
///
/// # Errors
///
/// Returns the first [`CoreRefusal`] in master13's order.
pub fn judge<'g>(
    module: &Module<'_>,
    ceiling: Option<&AutomationCeiling>,
    authorisations: &'g [Authorisation<'g>],
    act: &Act<'_>,
) -> Result<&'g Authorisation<'g>, CoreRefusal> {
    if act.class != Some(&ActionClass::Score) {
        return Err(CoreRefusal::Kind);
    }
    let authorisation = authorisations
        .iter()
        .find(|held| held.outputs.iter().any(|name| name == act.output) && bound(held, module))
        .ok_or(CoreRefusal::NotAuthorised)?;
    let derived = Some(&AutomationCeiling::UnattendedDerived);
    if module.ceiling != derived || ceiling != derived {
        return Err(CoreRefusal::Ceiling);
    }
    if *act.value != ValueState::Present {
        return Err(CoreRefusal::Value);
    }
    if !act.inputs_present {
        return Err(CoreRefusal::Inputs);
    }
    Ok(authorisation)
}
