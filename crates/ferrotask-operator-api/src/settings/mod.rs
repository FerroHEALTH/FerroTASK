// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The runtime settings groups: their names, their typed values and the
//! schema version they are read and written at (`docs/architecture.md`
//! section 25.11, owner decision 16).
//!
//! [`schema`] types every group with its safe default; every field is typed
//! and every unknown field refused. The checks that need the server's state
//! (the pinned tz database, cross-references, the CDR declaration) stay in
//! the server. No specification governs configuration: our own design.

pub mod change;
pub mod rights;
pub mod schema;

use std::fmt;

use crate::settings::schema::{
    Automation, Cdr, CdsClient, DecisionRecord, Groups, Journal, Limits, Locale, Retention, Roles,
    Systems, Terminology, Worklist,
};

/// The settings schema version this build reads and writes.
pub const SCHEMA_VERSION: i32 = 1;

/// A runtime settings group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// `terminology`.
    Terminology,
    /// `decision_record`.
    DecisionRecord,
    /// `automation`.
    Automation,
    /// `retention`.
    Retention,
    /// `journal`.
    Journal,
    /// `cds_clients`.
    CdsClients,
    /// `cdr`.
    Cdr,
    /// `systems`.
    Systems,
    /// `limits`.
    Limits,
    /// `locale`.
    Locale,
    /// `roles`.
    Roles,
    /// `worklist`.
    Worklist,
}

impl Group {
    /// Every group, in the order the store seeds them.
    pub const ALL: [Self; 12] = [
        Self::Terminology,
        Self::DecisionRecord,
        Self::Automation,
        Self::Retention,
        Self::Journal,
        Self::CdsClients,
        Self::Cdr,
        Self::Systems,
        Self::Limits,
        Self::Locale,
        Self::Roles,
        Self::Worklist,
    ];

    /// Returns the group's name as the store and the API name it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Terminology => "terminology",
            Self::DecisionRecord => "decision_record",
            Self::Automation => "automation",
            Self::Retention => "retention",
            Self::Journal => "journal",
            Self::CdsClients => "cds_clients",
            Self::Cdr => "cdr",
            Self::Systems => "systems",
            Self::Limits => "limits",
            Self::Locale => "locale",
            Self::Roles => "roles",
            Self::Worklist => "worklist",
        }
    }

    /// Returns the group `name` names.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|group| group.name() == name)
    }

    /// Returns the group's safe default.
    #[must_use]
    pub fn default_value(self) -> GroupValue {
        GroupValue::of(&Groups::default(), self)
    }
}

impl fmt::Display for Group {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One group's typed value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupValue {
    /// `terminology`.
    Terminology(Terminology),
    /// `decision_record`.
    DecisionRecord(DecisionRecord),
    /// `automation`.
    Automation(Automation),
    /// `retention`.
    Retention(Retention),
    /// `journal`.
    Journal(Journal),
    /// `cds_clients`.
    CdsClients(Vec<CdsClient>),
    /// `cdr`.
    Cdr(Cdr),
    /// `systems`.
    Systems(Systems),
    /// `limits`.
    Limits(Limits),
    /// `locale`.
    Locale(Locale),
    /// `roles`.
    Roles(Roles),
    /// `worklist`.
    Worklist(Worklist),
}

impl GroupValue {
    /// Returns the group of the value.
    #[must_use]
    pub const fn group(&self) -> Group {
        match self {
            Self::Terminology(_) => Group::Terminology,
            Self::DecisionRecord(_) => Group::DecisionRecord,
            Self::Automation(_) => Group::Automation,
            Self::Retention(_) => Group::Retention,
            Self::Journal(_) => Group::Journal,
            Self::CdsClients(_) => Group::CdsClients,
            Self::Cdr(_) => Group::Cdr,
            Self::Systems(_) => Group::Systems,
            Self::Limits(_) => Group::Limits,
            Self::Locale(_) => Group::Locale,
            Self::Roles(_) => Group::Roles,
            Self::Worklist(_) => Group::Worklist,
        }
    }

    /// Returns the value of `group` in `groups`.
    #[must_use]
    pub fn of(groups: &Groups, group: Group) -> Self {
        match group {
            Group::Terminology => Self::Terminology(groups.terminology.clone()),
            Group::DecisionRecord => Self::DecisionRecord(groups.decision_record.clone()),
            Group::Automation => Self::Automation(groups.automation.clone()),
            Group::Retention => Self::Retention(groups.retention.clone()),
            Group::Journal => Self::Journal(groups.journal.clone()),
            Group::CdsClients => Self::CdsClients(groups.cds_clients.clone()),
            Group::Cdr => Self::Cdr(groups.cdr.clone()),
            Group::Systems => Self::Systems(groups.systems.clone()),
            Group::Limits => Self::Limits(groups.limits.clone()),
            Group::Locale => Self::Locale(groups.locale.clone()),
            Group::Roles => Self::Roles(groups.roles.clone()),
            Group::Worklist => Self::Worklist(groups.worklist.clone()),
        }
    }

    /// Returns every group's value in `groups`.
    #[must_use]
    pub fn all(groups: &Groups) -> Vec<Self> {
        Group::ALL
            .into_iter()
            .map(|group| Self::of(groups, group))
            .collect()
    }

    /// Puts the value in its place in `groups`.
    pub fn apply(self, groups: &mut Groups) {
        match self {
            Self::Terminology(v) => groups.terminology = v,
            Self::DecisionRecord(v) => groups.decision_record = v,
            Self::Automation(v) => groups.automation = v,
            Self::Retention(v) => groups.retention = v,
            Self::Journal(v) => groups.journal = v,
            Self::CdsClients(v) => groups.cds_clients = v,
            Self::Cdr(v) => groups.cdr = v,
            Self::Systems(v) => groups.systems = v,
            Self::Limits(v) => groups.limits = v,
            Self::Locale(v) => groups.locale = v,
            Self::Roles(v) => groups.roles = v,
            Self::Worklist(v) => groups.worklist = v,
        }
    }
}

/// A value is written as its group's own JSON, with no tag.
impl serde::Serialize for GroupValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Terminology(v) => v.serialize(serializer),
            Self::DecisionRecord(v) => v.serialize(serializer),
            Self::Automation(v) => v.serialize(serializer),
            Self::Retention(v) => v.serialize(serializer),
            Self::Journal(v) => v.serialize(serializer),
            Self::CdsClients(v) => v.serialize(serializer),
            Self::Cdr(v) => v.serialize(serializer),
            Self::Systems(v) => v.serialize(serializer),
            Self::Limits(v) => v.serialize(serializer),
            Self::Locale(v) => v.serialize(serializer),
            Self::Roles(v) => v.serialize(serializer),
            Self::Worklist(v) => v.serialize(serializer),
        }
    }
}

/// A value whose field does not read as its group's schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    /// The path of the first field that does not read, such as
    /// `cds_clients[0].iss`.
    pub path: String,
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the field {} does not read", self.path)
    }
}

impl std::error::Error for Unread {}

/// Reads `json` as `T`, naming the path of the first field that does not
/// read.
///
/// # Errors
///
/// Returns [`Unread`] with the path of the first field that has the wrong
/// type, is unknown or is missing.
pub fn read<T: serde::de::DeserializeOwned>(json: &str) -> Result<T, Unread> {
    let mut deserializer = serde_json::Deserializer::from_str(json);
    serde_path_to_error::deserialize(&mut deserializer).map_err(|error| Unread {
        path: error.path().to_string(),
    })
}

/// Reads `json` as the typed value of `group`, with no range or
/// cross-reference check, which need the server's state.
///
/// # Errors
///
/// Returns [`Unread`] with the path of the first field that has the wrong
/// type, is unknown or is missing.
pub fn typed(group: Group, json: &str) -> Result<GroupValue, Unread> {
    Ok(match group {
        Group::Terminology => GroupValue::Terminology(read(json)?),
        Group::DecisionRecord => GroupValue::DecisionRecord(read(json)?),
        Group::Automation => GroupValue::Automation(read(json)?),
        Group::Retention => GroupValue::Retention(read(json)?),
        Group::Journal => GroupValue::Journal(read(json)?),
        Group::CdsClients => GroupValue::CdsClients(read(json)?),
        Group::Cdr => GroupValue::Cdr(read(json)?),
        Group::Systems => GroupValue::Systems(read(json)?),
        Group::Limits => GroupValue::Limits(read(json)?),
        Group::Locale => GroupValue::Locale(read(json)?),
        Group::Roles => GroupValue::Roles(read(json)?),
        Group::Worklist => GroupValue::Worklist(read(json)?),
    })
}
