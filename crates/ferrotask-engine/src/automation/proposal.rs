// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A proposal (A2a) and its confirmation (`docs/architecture.md` sections
//! 7.6, 7.8 and 10.1).
//!
//! A proposal changes nothing until a person acts. It shows what the action
//! would do, its effect, as the plan and the committed data stood when it
//! was made. A confirmation is a human action under the confirming person's
//! identity, and it is refused with the new effect when the action would now
//! do something other than the proposal showed; the performer may confirm
//! the new effect. The runtime workers hold the effect each kind of proposal
//! shows: the tasks a resume cancels and makes available, the operation and
//! arguments of a held dispatch, the output of an A2b fallback.

use std::fmt;

/// Who confirms a proposal.
#[derive(Clone, PartialEq, Eq)]
pub enum Confirmer {
    /// A person, by their token subject.
    Person(String),
    /// Anything other than a person: the service identity, a timer, a
    /// callback.
    NonHuman,
}

impl fmt::Debug for Confirmer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Person(_) => f.write_str("Confirmer::Person"),
            Self::NonHuman => f.write_str("Confirmer::NonHuman"),
        }
    }
}

/// A proposal posted to a person, showing `effect`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal<E> {
    /// The path of the element it proposes to act on.
    pub path: String,
    /// What the action would do, as the proposal shows it.
    pub effect: E,
}

/// A confirmed proposal: a human action under `by`.
#[derive(Clone, PartialEq, Eq)]
pub struct Confirmed<E> {
    by: String,
    effect: E,
}

impl<E: fmt::Debug> fmt::Debug for Confirmed<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Confirmed")
            .field("effect", &self.effect)
            .finish_non_exhaustive()
    }
}

impl<E> Confirmed<E> {
    /// Returns the token subject of the person who confirmed it, whose
    /// identity the action runs under.
    #[must_use]
    pub fn by(&self) -> &str {
        &self.by
    }

    /// Returns the effect the person confirmed.
    #[must_use]
    pub fn effect(&self) -> &E {
        &self.effect
    }
}

/// Why a confirmation is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ConfirmRefused<E: fmt::Debug> {
    /// Only a person confirms a proposal.
    #[error("only a person confirms a proposal")]
    NotAPerson,
    /// The action would now do something other than the proposal showed.
    #[error("the action's effect changed since the proposal was made")]
    Changed {
        /// What the action would now do, which the person may confirm.
        now: E,
    },
}

impl<E: PartialEq + fmt::Debug> Proposal<E> {
    /// Confirms the proposal, given what the action would do `now`.
    ///
    /// # Errors
    ///
    /// Returns [`ConfirmRefused::NotAPerson`] when the confirmer is no person,
    /// and [`ConfirmRefused::Changed`] with the new effect when `now` differs
    /// from what the proposal showed.
    pub fn confirm(self, by: Confirmer, now: E) -> Result<Confirmed<E>, ConfirmRefused<E>> {
        let Confirmer::Person(by) = by else {
            return Err(ConfirmRefused::NotAPerson);
        };
        if now != self.effect {
            return Err(ConfirmRefused::Changed { now });
        }
        Ok(Confirmed {
            by,
            effect: self.effect,
        })
    }
}
