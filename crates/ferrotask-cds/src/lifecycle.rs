// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A module's lifecycle state, read from the inherited
//! `description.lifecycle_state` (CDS 3.0.0 draft master03, Lifecycle).

use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;

/// The five lifecycle states of master03, the macro-states of BASE Artefact
/// Identification without `unmanaged`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleState {
    /// Being written; the version carries `-alpha` or `-beta`.
    Development,
    /// Offered for testing; the version carries `-rc`.
    ReleaseCandidate,
    /// Released, with the publication record.
    Published,
    /// No longer recommended, still evaluated for callers that name it.
    Deprecated,
    /// Abandoned before release, never loaded.
    Rejected,
}

impl LifecycleState {
    /// Reads `text`, `None` for a value outside the five.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "development" => Some(Self::Development),
            "release_candidate" => Some(Self::ReleaseCandidate),
            "published" => Some(Self::Published),
            "deprecated" => Some(Self::Deprecated),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }

    /// The state of `module`, `None` when it carries no description or a
    /// value outside the five (`L-LIFECYCLE-TEXT`).
    #[must_use]
    pub fn of(module: &DecisionModule) -> Option<Self> {
        module
            .description
            .as_deref()
            .and_then(|description| Self::parse(&description.lifecycle_state))
    }

    /// The state as written.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::ReleaseCandidate => "release_candidate",
            Self::Published => "published",
            Self::Deprecated => "deprecated",
            Self::Rejected => "rejected",
        }
    }

    /// True for `published` and `deprecated`, the states whose version
    /// carries no modifier.
    #[must_use]
    pub fn is_released(self) -> bool {
        matches!(self, Self::Published | Self::Deprecated)
    }
}
