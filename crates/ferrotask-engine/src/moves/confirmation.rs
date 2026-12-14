// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The confirmation rule of the PROC 2.0.0 draft ("Engine moves,
//! confirmation and the never-list", *Confirmation*).
//!
//! A move the engine derives from patient data is a `PROPOSAL`; a move
//! derived from workflow facts takes effect at once. The loader refuses
//! `confirmation = none` on a patient-derived move (rule D10,
//! `ferrotask_tp`), so no loaded definition carries one.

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

/// A `confirmation` the rule refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PolicyRefusal {
    /// The value is outside the `CONFIRMATION_POLICY` set.
    #[error("{0:?} is not a CONFIRMATION_POLICY")]
    NotAPolicy(String),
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
