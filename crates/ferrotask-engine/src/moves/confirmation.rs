// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The confirmation rule of the PROC 2.0.0 draft ("Engine moves,
//! confirmation and the never-list", *Confirmation*).
//!
//! A move the engine derives from patient data is a `PROPOSAL` unless the
//! definition's `START_SPEC`, `EXIT_SPEC` or `CHOICE_GROUP` sets
//! `confirmation = none`. A move derived from workflow facts takes effect at
//! once. The draft lets an engine refuse to load `none` on a patient-derived
//! move where its deployment does not allow it; [`admit`] is that check.

use openehr_proc::draft::proc_2_0::definition::confirmation_policy::ConfirmationPolicy;

use crate::condition::context::Origin;

/// Whether an engine move takes effect when the engine makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The move takes effect at once, recorded as the engine's.
    AtOnce,
    /// The move is a pending `PROPOSAL` a person confirms or rejects.
    Propose,
}

/// Whether a deployment loads `confirmation = none` on a move derived from
/// patient data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Unconfirmed {
    /// The deployment loads it, for moves a clinical safety review accepted.
    Allowed,
    /// The deployment refuses it at load.
    #[default]
    Refused,
}

/// A `confirmation` the rule refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PolicyRefusal {
    /// The value is outside the `CONFIRMATION_POLICY` set.
    #[error("{0:?} is not a CONFIRMATION_POLICY")]
    NotAPolicy(String),
    /// `none` on a move derived from patient data, which the deployment does
    /// not allow.
    #[error("confirmation none on a move derived from patient data is not allowed here")]
    UnconfirmedPatientMove,
}

/// Returns whether a move derived from data of `origin`, under `policy`,
/// takes effect at once.
///
/// # Errors
///
/// Returns [`PolicyRefusal::NotAPolicy`] for a policy outside its set.
pub fn effect(policy: &ConfirmationPolicy, origin: Origin) -> Result<Effect, PolicyRefusal> {
    match (policy, origin) {
        (ConfirmationPolicy::Other(value), _) => Err(PolicyRefusal::NotAPolicy(value.clone())),
        (_, Origin::Workflow) | (ConfirmationPolicy::None, Origin::Patient) => Ok(Effect::AtOnce),
        (ConfirmationPolicy::Required, Origin::Patient) => Ok(Effect::Propose),
    }
}

/// Checks at load a definition's `policy` on a move whose condition reads
/// data of `origin`, under the deployment's `unconfirmed` setting.
///
/// # Errors
///
/// Returns [`PolicyRefusal::NotAPolicy`] for a policy outside its set and
/// [`PolicyRefusal::UnconfirmedPatientMove`] for `none` on a move derived
/// from patient data where the deployment refuses it.
pub fn admit(
    policy: &ConfirmationPolicy,
    origin: Origin,
    unconfirmed: Unconfirmed,
) -> Result<Effect, PolicyRefusal> {
    let effect = effect(policy, origin)?;
    if *policy == ConfirmationPolicy::None
        && origin == Origin::Patient
        && unconfirmed == Unconfirmed::Refused
    {
        return Err(PolicyRefusal::UnconfirmedPatientMove);
    }
    Ok(effect)
}
