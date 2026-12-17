// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An artefact's lifecycle state.
//!
//! The states are the macro-states of BASE Artefact Identification without
//! `unmanaged`, as the PROC 2.0.0 draft ("Identifiers") and the CDS 3.0.0
//! draft (master03, "Lifecycle") spell them in
//! `description.lifecycle_state`.

use serde::{Deserialize, Serialize};

/// The five lifecycle states of an artefact (CDS 3.0.0 draft master03,
/// `Inv_lifecycle_state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleState {
    /// Being written; the version carries `alpha` or `beta`.
    Development,
    /// Offered for testing; the version carries `rc`.
    ReleaseCandidate,
    /// Released, signed and approved; the version carries no modifier.
    Published,
    /// No longer recommended, still evaluated for callers that name it.
    Deprecated,
    /// Abandoned before release, never loaded.
    Rejected,
}

impl LifecycleState {
    /// Every state, in the order an artefact goes through them.
    pub const ALL: [Self; 5] = [
        Self::Development,
        Self::ReleaseCandidate,
        Self::Published,
        Self::Deprecated,
        Self::Rejected,
    ];

    /// The state as the drafts spell it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::ReleaseCandidate => "release_candidate",
            Self::Published => "published",
            Self::Deprecated => "deprecated",
            Self::Rejected => "rejected",
        }
    }

    /// The state the drafts spell `text`, `None` for any other text.
    #[must_use]
    pub fn named(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == text)
    }

    /// True for `published` and `deprecated`, the states whose version
    /// carries no modifier (CDS 3.0.0 draft master03,
    /// `Inv_identifier_matches_state`).
    #[must_use]
    pub const fn is_released(self) -> bool {
        matches!(self, Self::Published | Self::Deprecated)
    }

    /// True for `published` and `release_candidate`, the states a work plan
    /// runs in: `create_execution` and `replace_execution` refuse every
    /// other (PROC 2.0.0 draft, "Execution operations").
    #[must_use]
    pub const fn admits_execution(self) -> bool {
        matches!(self, Self::Published | Self::ReleaseCandidate)
    }
}

#[cfg(test)]
mod tests {
    use super::LifecycleState;

    #[test]
    fn every_state_reads_back_from_its_spelling() {
        for state in LifecycleState::ALL {
            assert_eq!(Some(state), LifecycleState::named(state.as_str()));
        }
    }

    #[test]
    fn a_spelling_outside_the_five_names_no_state() {
        for text in ["draft", "unmanaged", "Published", "release-candidate", ""] {
            assert_eq!(None, LifecycleState::named(text), "{text}");
        }
    }

    #[test]
    fn the_serde_form_is_the_drafts_spelling() {
        for state in LifecycleState::ALL {
            let json = serde_json::to_string(&state).unwrap();
            assert_eq!(format!("\"{}\"", state.as_str()), json);
            assert_eq!(
                state,
                serde_json::from_str::<LifecycleState>(&json).unwrap()
            );
        }
        assert!(serde_json::from_str::<LifecycleState>("\"unmanaged\"").is_err());
    }

    #[test]
    fn only_published_and_deprecated_are_released() {
        let released: Vec<LifecycleState> = LifecycleState::ALL
            .into_iter()
            .filter(|state| state.is_released())
            .collect();
        assert_eq!(
            vec![LifecycleState::Published, LifecycleState::Deprecated],
            released
        );
    }

    #[test]
    fn a_work_plan_runs_only_when_published_or_a_release_candidate() {
        for (state, runs) in [
            (LifecycleState::Development, false),
            (LifecycleState::ReleaseCandidate, true),
            (LifecycleState::Published, true),
            (LifecycleState::Deprecated, false),
            (LifecycleState::Rejected, false),
        ] {
            assert_eq!(runs, state.admits_execution(), "{}", state.as_str());
        }
    }
}
