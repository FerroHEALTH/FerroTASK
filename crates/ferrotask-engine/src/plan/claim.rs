// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The principal performer's claim on a task plan (TP §8.2.1, §8.2.2).
//!
//! "The principal performer is considered to have been allocated when the
//! work is claimed by the worker, and a live communication channel has been
//! established between the TP engine and the worker" (TP §8.2.1).
//! FerroTASK reads the channel as the claim's session: a claim is live while
//! the claiming worklist client renews it within the deployment's
//! inactivity time, and a claim that lapses, or that its performer
//! releases, is a §8.2.2 de-allocation (`docs/architecture.md` section 7.7,
//! FerroTASK's own design).

use std::collections::BTreeMap;
use std::fmt;

use jiff::{SignedDuration, Timestamp};

/// A performer, by the subject of the SMART access token that claims the
/// work (`docs/architecture.md` section 7.7).
#[derive(Clone, PartialEq, Eq)]
pub struct Performer(String);

impl Performer {
    /// Creates a performer from the access token's subject.
    #[must_use]
    pub fn new(subject: impl Into<String>) -> Self {
        Self(subject.into())
    }
}

impl fmt::Debug for Performer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Performer(..)")
    }
}

/// How long a claim stays live with no renewal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InactivityTime(SignedDuration);

impl InactivityTime {
    /// Creates an inactivity time.
    ///
    /// # Errors
    ///
    /// Returns [`ClaimError::InactivityTime`] for a duration that is not
    /// positive.
    pub fn new(time: SignedDuration) -> Result<Self, ClaimError> {
        if time <= SignedDuration::ZERO {
            return Err(ClaimError::InactivityTime);
        }
        Ok(Self(time))
    }
}

/// A refused claim.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ClaimError {
    /// Another performer holds a live claim on the task plan.
    #[error("task plan {task_plan} is claimed by another performer")]
    ClaimedByAnother {
        /// The task plan's index.
        task_plan: u32,
    },
    /// The performer holds no live claim to renew or release.
    #[error("task plan {task_plan} holds no live claim of this performer")]
    NotClaimed {
        /// The task plan's index.
        task_plan: u32,
    },
    /// The inactivity time is not a positive duration.
    #[error("the inactivity time is not a positive duration")]
    InactivityTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Claim {
    performer: Performer,
    renewed_at: Timestamp,
}

/// The principal performers' claims on the task plans of one instance, by
/// task plan index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Claims(BTreeMap<u32, Claim>);

impl Claims {
    /// Records `performer`'s claim on `task_plan` at `at`.
    ///
    /// # Errors
    ///
    /// Returns [`ClaimError::ClaimedByAnother`] while another performer's
    /// claim is live.
    pub fn claim(
        &mut self,
        task_plan: u32,
        performer: Performer,
        at: Timestamp,
        inactivity: InactivityTime,
    ) -> Result<(), ClaimError> {
        if let Some(held) = self.0.get(&task_plan)
            && held.performer != performer
            && is_live(held, at, inactivity)
        {
            return Err(ClaimError::ClaimedByAnother { task_plan });
        }
        self.0.insert(
            task_plan,
            Claim {
                performer,
                renewed_at: at,
            },
        );
        Ok(())
    }

    /// Renews `performer`'s live claim on `task_plan` at `at`.
    ///
    /// # Errors
    ///
    /// Returns [`ClaimError::NotClaimed`] when the performer holds no live
    /// claim: a lapsed claim was a de-allocation, and the performer claims
    /// again.
    pub fn renew(
        &mut self,
        task_plan: u32,
        performer: &Performer,
        at: Timestamp,
        inactivity: InactivityTime,
    ) -> Result<(), ClaimError> {
        match self.0.get_mut(&task_plan) {
            Some(held) if held.performer == *performer && is_live(held, at, inactivity) => {
                held.renewed_at = at;
                Ok(())
            }
            _ => Err(ClaimError::NotClaimed { task_plan }),
        }
    }

    /// Releases `performer`'s claim on `task_plan`, the active disconnect of
    /// TP §8.2.2.
    ///
    /// # Errors
    ///
    /// Returns [`ClaimError::NotClaimed`] when the performer holds no claim.
    pub fn release(&mut self, task_plan: u32, performer: &Performer) -> Result<(), ClaimError> {
        match self.0.get(&task_plan) {
            Some(held) if held.performer == *performer => {
                self.0.remove(&task_plan);
                Ok(())
            }
            _ => Err(ClaimError::NotClaimed { task_plan }),
        }
    }

    /// Reports whether `task_plan` has a live claim at `now`.
    #[must_use]
    pub fn is_live(&self, task_plan: u32, now: Timestamp, inactivity: InactivityTime) -> bool {
        self.0
            .get(&task_plan)
            .is_some_and(|held| is_live(held, now, inactivity))
    }
}

fn is_live(claim: &Claim, now: Timestamp, inactivity: InactivityTime) -> bool {
    claim
        .renewed_at
        .checked_add(inactivity.0)
        .is_ok_and(|lapses| now < lapses)
}
