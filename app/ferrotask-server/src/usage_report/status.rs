// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK's `status` object in the report, within `FerroPULSE`'s report
//! v2 contract (`docs/report-v2.md` §`status`).
//!
//! Every type here is closed: a member that is not declared cannot be
//! serialized, so a report names no artefact, no URL, no EHR and no host.
//! No specification governs the report: our own design.

use serde::Serialize;

use crate::config::Profile;

/// The deployment profile, as a report token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfileToken {
    /// A deployment that reaches patient data.
    Production,
    /// A run on a developer's machine.
    Development,
}

impl From<Profile> for ProfileToken {
    fn from(profile: Profile) -> Self {
        match profile {
            Profile::Production => Self::Production,
            Profile::Development => Self::Development,
        }
    }
}

/// FerroTASK's `status` object, carried by both events.
///
/// An absent member is a fact this process could not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    /// The deployment profile.
    pub profile: ProfileToken,
    /// Whether the store answered its readiness check, every migration of
    /// this build applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store_ok: Option<bool>,
    /// Whether the replica serves its runtime settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_ok: Option<bool>,
}
