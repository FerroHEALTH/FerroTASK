// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The access record of an operator step.
//!
//! A step is a halt, its release and the lift of safe mode
//! (`docs/architecture.md` section 25.10), an erasure run and its decisions
//! (section 8.5), or a runtime settings step (section 25.11). Each names who took the step and why, and the resource it changed, and
//! no patient: a halt names its scope, an erasure only the destroyed key's
//! id, a settings step its group and proposal and never a setting value. Its place is reserved before the step commits, so a step whose
//! record has no place is refused with nothing stored, and the record is
//! stored with how the step ended. No specification governs this: our own
//! design.

use ehds_logging::classify::Evidence;
use ehds_logging::record::{Accessor, Action, Coded, DataSubject, Outcome};

use crate::audit::{Access, AccessLog, Place, Unrecorded, person};
use crate::settings::rights::Person;

/// The code system FerroTASK names its operator roles in.
// NOTE: no specification governs this: our own design; the roles are the `roles` runtime
// setting's claims (docs/architecture.md section 25.11), named in a namespace we own.
pub const ROLE_SYSTEM: &str = "urn:ferrotask:role";

/// One operator step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step<'a> {
    /// A halt switch set, on the scope it names.
    Halt(&'a str),
    /// A halt switch released, on the scope it names.
    Release(&'a str),
    /// Safe mode lifted.
    Lift,
    /// A subject's erasure run, by the destroyed subject key's id.
    Erase(&'a str),
    /// An erasure run that failed before it destroyed a key.
    EraseFailed,
    /// An erasure candidate confirmed, by its subject key's id.
    Confirm(&'a str),
    /// An erasure candidate dismissed, by its subject key's id.
    Dismiss(&'a str),
    /// A runtime settings step (`docs/architecture.md` section 25.11): the
    /// step asked for, the settings group it changes when known, and the
    /// proposal it decides.
    Setting {
        /// The step: `propose`, `approve`, `refuse` or `withdraw`.
        step: SettingStep,
        /// The settings group, by its name.
        group: Option<&'a str>,
        /// The proposal decided.
        proposal: Option<i64>,
    },
    /// A contest of an A2b output recorded, by its decision record's id.
    Contest(&'a str),
    /// A reviewer's outcome on a contest recorded, by the contest's id.
    ContestOutcome(&'a str),
    /// The contests awaiting review read.
    OpenContests,
    /// A contest's statement read, by the contest's id.
    ContestStatement(&'a str),
}

/// A runtime settings step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingStep {
    /// A change proposed, or taken at once when its class allows.
    Propose,
    /// A proposal approved.
    Approve,
    /// A proposal refused.
    Refuse,
    /// A proposal withdrawn by its proposer.
    Withdraw,
}

impl Step<'_> {
    /// Returns the operation and the action the step is recorded as.
    const fn operation(self) -> (&'static str, Action) {
        match self {
            Self::Halt(_) => ("halt_set", Action::Update),
            Self::Release(_) => ("halt_release", Action::Update),
            Self::Lift => ("safe_mode_lift", Action::Update),
            Self::Erase(_) | Self::EraseFailed => ("erasure_run", Action::Delete),
            Self::Confirm(_) => ("erasure_confirm", Action::Update),
            Self::Dismiss(_) => ("erasure_dismiss", Action::Update),
            Self::Setting { step, .. } => match step {
                SettingStep::Propose => ("settings_propose", Action::Create),
                SettingStep::Approve => ("settings_approve", Action::Update),
                SettingStep::Refuse => ("settings_refuse", Action::Update),
                SettingStep::Withdraw => ("settings_withdraw", Action::Update),
            },
            Self::Contest(_) => ("contest_record", Action::Create),
            Self::ContestOutcome(_) => ("contest_review", Action::Create),
            Self::OpenContests => ("contest_list", Action::Read),
            Self::ContestStatement(_) => ("contest_statement", Action::Read),
        }
    }

    /// Returns the resource the step changed.
    fn resource(self) -> Option<String> {
        match self {
            Self::Halt(scope) | Self::Release(scope) => Some(format!("halt/{scope}")),
            Self::Lift | Self::EraseFailed => None,
            Self::Erase(key) | Self::Confirm(key) | Self::Dismiss(key) => {
                Some(format!("subject-key/{key}"))
            }
            Self::Setting {
                group, proposal, ..
            } => Some(match (group, proposal) {
                (Some(group), Some(proposal)) => format!("settings/{group}/proposal/{proposal}"),
                (Some(group), None) => format!("settings/{group}"),
                (None, Some(proposal)) => format!("settings/proposal/{proposal}"),
                (None, None) => String::from("settings"),
            }),
            Self::Contest(decision) => Some(format!("decision/{decision}/contest")),
            Self::ContestOutcome(contest) | Self::ContestStatement(contest) => {
                Some(format!("contest/{contest}"))
            }
            Self::OpenContests => Some(String::from("contest")),
        }
    }
}

/// Returns the accessor of `person`, under the roles they hold, taking a
/// step for `reason`.
#[must_use]
pub fn operator(person: &Person, reason: Option<&str>) -> Accessor {
    let roles = person
        .roles()
        .map(|role| Coded {
            system: Some(ROLE_SYSTEM.to_owned()),
            code: role.as_str().to_owned(),
        })
        .collect();
    crate::audit::person(person.subject(), roles, reason)
}

/// Returns the accessor of the person a command line names as `by`, taking
/// a step for `reason`.
#[must_use]
pub fn named(by: &str, reason: Option<&str>) -> Accessor {
    person(by, Vec::new(), reason)
}

/// Returns the access of `step` by `accessor`, which ended as `outcome`.
#[must_use]
pub fn access(step: Step<'_>, accessor: Accessor, outcome: Outcome) -> Access {
    let (operation, action) = step.operation();
    Access {
        accessor,
        action,
        operation,
        outcome,
        description: None,
        subject: DataSubject::default(),
        // NOTE: Regulation (EU) 2025/327 Annex II 3.2(c); an operator step reads no
        // clinical data, so the record holds data of no category.
        evidence: Evidence::no_category(),
        delivered: None,
        origin: None,
        resource: step.resource(),
        stored_query: None,
        request_id: None,
        correlation: None,
    }
}

/// Reserves the place of a step's record before it commits.
///
/// # Errors
///
/// Returns [`Unrecorded`] when the sink has no room, and the step is
/// refused with nothing stored.
pub async fn reserve(log: &AccessLog) -> Result<Place, Unrecorded> {
    log.reserve().await
}

/// Stores `access` in `place`, logging a record lost after its step
/// committed, which stands.
pub async fn settle(place: Place, access: Access) {
    if let Err(error) = place.store(access).await {
        // NOTE: Regulation (EU) 2025/327 Annex II 3.2; the step is committed with its journal
        // entry, so it stands and the lost record is logged for the operator.
        tracing::error!(error = %error, "the access record of an operator step could not be stored");
    }
}
