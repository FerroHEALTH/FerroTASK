// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The settings documents of the REST API: a group's current value, a
//! change request, a proposal and a decision on one
//! (`docs/architecture.md` sections 11.1 and 25.11).
//!
//! A value travels as the JSON the store keeps; [`super::typed`] reads it
//! as its group's typed value. No specification governs the binding of the
//! settings: our own design.

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

/// `GET /setting` and `GET /setting/{group}`: a group's current value.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Current {
    /// The group's name.
    pub group: String,
    /// The settings version of the row, which a change names in `If-Match`.
    pub version: i64,
    /// The settings schema version the value is written at.
    pub schema_version: i32,
    /// The value.
    pub value: Box<RawValue>,
}

/// What a change request changes: a settings group, or a user mapping of
/// section 11.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    /// A settings group's value.
    Setting,
    /// A user mapping.
    UserMapping,
}

/// The kind of an entry of `GET /change_request`, read before the entry
/// itself, since the list holds both kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Kinded {
    /// The entry's kind.
    pub kind: ChangeKind,
}

/// An open change request of a settings group.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SettingChange {
    /// The change request's id.
    pub uid: i64,
    /// Always [`ChangeKind::Setting`].
    pub kind: ChangeKind,
    /// The group it changes.
    pub group: String,
    /// The settings version it replaces.
    pub replaces: Option<i64>,
    /// The person who proposed it, as their token names them.
    pub proposer: String,
    /// The value proposed.
    pub value: Box<RawValue>,
}

/// `POST /change_request`: a group's proposed value, under `If-Match` on
/// the group's version.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    /// The group it changes.
    pub group: String,
    /// The value proposed.
    pub value: Box<RawValue>,
}

/// `POST /change_request/{id}/decision`: approves or refuses a change
/// request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    /// The state decided.
    pub state: Decided,
}

/// The state a decision gives a change request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decided {
    /// The change takes effect.
    Approved,
    /// The change is dropped.
    Refused,
}

/// What a decision came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outcome {
    /// The change took effect as the settings version `version`.
    Approved {
        /// The new settings version.
        version: i64,
    },
    /// The change was dropped.
    Refused,
}
