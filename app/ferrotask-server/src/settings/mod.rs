// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Runtime settings: every operational setting, one row per group in the
//! store.
//!
//! Every replica reads them; each write is validated, journalled and takes
//! effect without a restart (`docs/architecture.md` section 25.11, owner decision
//! 16).
//!
//! [`schema`] types every group at [`SCHEMA_VERSION`] with its safe
//! default, [`validate`] refuses a value with every failing field path,
//! [`rights`] decides who may propose and approve each change, [`service`]
//! commits each step through the journal outbox, [`snapshot`] is the
//! immutable view every request reads, [`migrate`] seeds the defaults and
//! migrates stored rows, and [`document`] reads a settings document for an
//! offline check. No specification governs configuration: our own design.

pub mod document;
pub mod migrate;
pub mod rights;
pub mod schema;
pub mod service;
pub mod snapshot;
pub mod validate;

use std::fmt;

use ferrotask_store::journal::JournalError;
use ferrotask_store::settings::SettingsError;

use crate::journal::Lane;

use crate::settings::schema::{
    Automation, Cdr, CdsClient, DecisionRecord, Groups, Journal, Limits, Locale, Retention, Roles,
    System, Terminology, Worklist,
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
    Systems(Vec<System>),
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

    /// Returns the value as the JSON the store keeps.
    ///
    /// # Errors
    ///
    /// Returns the encoder's error, which a typed value never raises.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        match self {
            Self::Terminology(v) => serde_json::to_string(v),
            Self::DecisionRecord(v) => serde_json::to_string(v),
            Self::Automation(v) => serde_json::to_string(v),
            Self::Retention(v) => serde_json::to_string(v),
            Self::Journal(v) => serde_json::to_string(v),
            Self::CdsClients(v) => serde_json::to_string(v),
            Self::Cdr(v) => serde_json::to_string(v),
            Self::Systems(v) => serde_json::to_string(v),
            Self::Limits(v) => serde_json::to_string(v),
            Self::Locale(v) => serde_json::to_string(v),
            Self::Roles(v) => serde_json::to_string(v),
            Self::Worklist(v) => serde_json::to_string(v),
        }
    }
}

/// What a settings write the store refused means for the change.
#[derive(Debug)]
pub(crate) enum Refused {
    /// The store is in safe mode, or entered it on this write.
    SafeMode,
    /// The sink cannot be written.
    SinkUnavailable,
    /// Any other failure.
    Other(SettingsError),
}

/// Judges the failed write `error` once its transaction is rolled back: a
/// restore the append found enters safe mode (`docs/architecture.md`
/// section 8.5, "The check").
pub(crate) async fn judge(lane: &Lane, error: SettingsError) -> Refused {
    match error {
        SettingsError::Journal(JournalError::SafeMode | JournalError::ReplayPending) => {
            Refused::SafeMode
        }
        SettingsError::Journal(JournalError::SinkUnavailable) => Refused::SinkUnavailable,
        SettingsError::Journal(error) if error.is_restore() => match lane.enter_safe_mode().await {
            Ok(_) => Refused::SafeMode,
            Err(entry) => Refused::Other(SettingsError::Journal(entry)),
        },
        other => Refused::Other(other),
    }
}
