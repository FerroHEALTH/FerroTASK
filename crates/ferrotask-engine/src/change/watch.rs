// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The watched data requirements of a Task Planning definition and when a
//! variable is read again (PROC 2.0.0 draft, "Data requirements and change
//! detection").
//!
//! [`specs`] takes every `EXTERNAL_VARIABLE` populated by a `QUERY_CALL` or
//! a non-decision `SYSTEM_CALL` that states `data_requirements`, checks each
//! requirement as [`Reader::Watch`] reads it, and reads its refresh policy
//! into a [`Refresh`]. A variable whose policy is `on_change` is watched:
//! the engine arms one watch per requirement, keyed by the EHR and the
//! requirement's archetype id, in the scope of the item that needs it.
//! [`Refresh::reads`] says whether an occasion reads a variable again, and
//! [`staleness`] whether the newest entry a read returned has passed the
//! requirement's `currency`, measured on the entry's anchor time as the CDS
//! 3.0.0 draft defines it (master06, "The retrieve", step 4). [`newest`]
//! reads that anchor from the rows of a requirement's compiled query, and
//! [`stale_at`] gives the instant the entry becomes stale, when the engine
//! reads the variable again.

use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use openehr_proc::draft::proc_2_0::definition::call::Call;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::external_variable::ExternalVariable;
use openehr_proc::draft::proc_2_0::definition::refresh_policy::RefreshPolicy;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCall;
use openehr_rm::Generation;

use crate::cdr::Rows;
use crate::retrieve::compile::{CompiledRequirement, Reader, RequirementError};
use crate::retrieve::rows::Anchor;
use crate::retrieve::templates::Templates;
use crate::temporal::{self, Duration, DurationFault, OutOfRange};

/// Why a variable's watch is refused at load.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WatchError {
    /// A data requirement is refused.
    #[error(transparent)]
    Requirement(#[from] RequirementError),
    /// `refresh` names no `REFRESH_POLICY` value.
    #[error("{path}: {value:?} is no REFRESH_POLICY value")]
    Refresh {
        /// The JSON pointer of the member.
        path: String,
        /// The value it names.
        value: String,
    },
    /// `max_read_age` is no duration the engine can measure by.
    #[error("{path}: the read age is refused")]
    MaxReadAge {
        /// The JSON pointer of the member.
        path: String,
        /// Why it is refused.
        #[source]
        fault: DurationFault,
    },
    /// `max_read_age` is negative.
    #[error("{path}: the read age is negative")]
    MaxReadAgeNegative {
        /// The JSON pointer of the member.
        path: String,
    },
}

/// When a variable is read again, from its `refresh` and `max_read_age`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// Read once, when the item execution that scopes it is created.
    Activation,
    /// Read when a condition that needs it is evaluated, unless the last
    /// read is younger than the age, when one is given.
    Use {
        /// The age a read may reach before a use reads again.
        max_read_age: Option<Duration>,
    },
    /// Read when a change matches one of its requirements.
    Change,
}

/// What may read a variable again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occasion {
    /// The item execution that scopes the variable is created.
    Activation,
    /// A condition that reads the variable is evaluated.
    Use,
    /// A change matched one of the variable's requirements.
    Change,
}

impl Refresh {
    /// Reads the policy of `variable`, found at the JSON pointer `path`.
    ///
    /// # Errors
    ///
    /// Returns [`WatchError::Refresh`] for a value outside `REFRESH_POLICY`
    /// and [`WatchError::MaxReadAge`] or [`WatchError::MaxReadAgeNegative`]
    /// for a read age the engine cannot measure by.
    pub fn of(variable: &ExternalVariable, path: &str) -> Result<Self, WatchError> {
        match &variable.refresh {
            RefreshPolicy::OnActivation => Ok(Self::Activation),
            RefreshPolicy::OnChange => Ok(Self::Change),
            RefreshPolicy::OnUse => {
                let at = format!("{path}/max_read_age");
                let max_read_age = variable
                    .max_read_age
                    .as_deref()
                    .map(Duration::read)
                    .transpose()
                    .map_err(|fault| WatchError::MaxReadAge {
                        path: at.clone(),
                        fault,
                    })?;
                if max_read_age.is_some_and(|age| age.is_negative()) {
                    return Err(WatchError::MaxReadAgeNegative { path: at });
                }
                Ok(Self::Use { max_read_age })
            }
            RefreshPolicy::Other(value) => Err(WatchError::Refresh {
                path: format!("{path}/refresh"),
                value: value.clone(),
            }),
        }
    }

    /// Returns whether `occasion` at `now` reads the variable again, whose
    /// last read was at `last_read`, or which was never read.
    ///
    /// A variable never read is read on any occasion. Otherwise
    /// `on_activation` reads only at activation, `on_change` at activation
    /// and on a change, and `on_use` on a use whose last read is not
    /// younger than `max_read_age`.
    ///
    /// # Errors
    ///
    /// Returns [`OutOfRange`] when `now` less the read age leaves the range
    /// of a date-time.
    pub fn reads(
        &self,
        occasion: Occasion,
        last_read: Option<&ZonedDateTime>,
        now: &ZonedDateTime,
    ) -> Result<bool, OutOfRange> {
        let Some(last_read) = last_read else {
            return Ok(true);
        };
        Ok(match (self, occasion) {
            (Self::Activation | Self::Change, Occasion::Activation)
            | (Self::Change, Occasion::Change)
            | (Self::Use { max_read_age: None }, Occasion::Use) => true,
            (
                Self::Use {
                    max_read_age: Some(age),
                },
                Occasion::Use,
            ) => last_read.timestamp() <= temporal::minus(now, age)?.timestamp(),
            _ => false,
        })
    }
}

/// The checked requirements of one external variable and its policy.
#[derive(Debug, Clone, PartialEq)]
pub struct WatchSpec {
    variable: String,
    refresh: Refresh,
    requirements: Vec<CompiledRequirement>,
}

impl WatchSpec {
    /// Returns the variable's name.
    #[must_use]
    pub fn variable(&self) -> &str {
        &self.variable
    }

    /// Returns when the variable is read again.
    #[must_use]
    pub fn refresh(&self) -> Refresh {
        self.refresh
    }

    /// Returns the variable's requirements, each checked as
    /// [`Reader::Watch`] reads it.
    #[must_use]
    pub fn requirements(&self) -> &[CompiledRequirement] {
        &self.requirements
    }

    /// Returns whether a change re-reads the variable, so the engine arms a
    /// watch for each requirement while the item that needs it is open.
    #[must_use]
    pub fn is_watched(&self) -> bool {
        self.refresh == Refresh::Change
    }
}

/// Returns the watch spec of each external variable of `variables` that
/// a call reads and that states `data_requirements`, in list order.
///
/// `variables` is the context list at the JSON pointer `path`, and the
/// call is a `QUERY_CALL` or a non-decision `SYSTEM_CALL`.
///
/// A variable a `DECISION_CALL` populates is left out: its module's
/// `all_data_requirements ()` say what concerns it (PROC 2.0.0 draft,
/// "Evaluation").
///
/// # Errors
///
/// Returns the first [`WatchError`] of a variable's requirements or policy.
pub fn specs(
    variables: &[ContextVariable],
    rm: Generation,
    templates: &Templates,
    path: &str,
) -> Result<Vec<WatchSpec>, WatchError> {
    let mut specs = Vec::new();
    for (index, variable) in variables.iter().enumerate() {
        let ContextVariable::ExternalVariable(variable) = variable else {
            continue;
        };
        let read_by_call = match &variable.populating_call {
            Call::QueryCall(_) | Call::SystemCall(SystemCall::SystemCall(_)) => true,
            Call::SystemCall(SystemCall::DecisionCall(_)) => false,
        };
        let Some(requirements) = variable.data_requirements.as_deref() else {
            continue;
        };
        if !read_by_call {
            continue;
        }
        let at = format!("{path}/{index}");
        specs.push(WatchSpec {
            variable: variable.name.clone(),
            refresh: Refresh::of(variable, &at)?,
            requirements: CompiledRequirement::compile_all(
                requirements,
                Reader::Watch,
                rm,
                templates,
                &format!("{at}/data_requirements"),
            )?,
        });
    }
    Ok(specs)
}

/// How the newest entry a read returned stands against a `currency`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Staleness {
    /// Every instant its anchor covers is within the currency.
    Current,
    /// Its anchor covers instants on both sides of the limit, such as a
    /// date whose day the limit falls in.
    Uncertain,
    /// It has passed the currency, or it has no anchor time to measure.
    Stale,
}

/// Returns how `newest`, the anchor of the newest matching entry a read
/// returned, stands at `now` against `requirement`'s `currency`; `None`
/// when the requirement sets none.
///
/// A stale entry reads the variable again (PROC 2.0.0 draft, "Data
/// requirements and change detection").
///
/// # Errors
///
/// Returns [`OutOfRange`] when `now` less the currency leaves the range of
/// a date-time.
pub fn staleness(
    requirement: &CompiledRequirement,
    newest: &Anchor,
    now: &ZonedDateTime,
) -> Result<Option<Staleness>, OutOfRange> {
    let Some(currency) = requirement.currency() else {
        return Ok(None);
    };
    let limit = temporal::minus(now, currency)?.timestamp();
    Ok(Some(match newest.interval() {
        // NOTE: CDS 3.0.0 draft master06 "The retrieve" step 3; with a currency an entry with no anchor time is excluded, so it is never current.
        None => Staleness::Stale,
        Some((_, latest)) if latest < limit => Staleness::Stale,
        Some((earliest, _)) if earliest < limit => Staleness::Uncertain,
        Some(_) => Staleness::Current,
    }))
}

/// A `DV_DATE_TIME` or `DV_DATE` as canonical JSON, by its value.
#[derive(Debug, serde::Deserialize)]
struct Temporal {
    value: String,
}

/// The members of an entry that give its default anchor time.
#[derive(Debug, serde::Deserialize)]
struct EntryTimes {
    time: Option<Temporal>,
    data: Option<History>,
}

/// The `HISTORY` of an `OBSERVATION`.
#[derive(Debug, serde::Deserialize)]
struct History {
    origin: Option<Temporal>,
    events: Option<Vec<Event>>,
}

/// One `EVENT` of a `HISTORY`.
#[derive(Debug, serde::Deserialize)]
struct Event {
    archetype_node_id: Option<String>,
    time: Option<Temporal>,
}

/// Reads an ISO 8601 date-time or date into the instants it covers, a
/// value with no offset in `zone`.
fn anchor_of(value: &str, zone: &TimeZone) -> Option<Anchor> {
    if let Ok(at) = value.parse::<Timestamp>() {
        return Some(Anchor::instant(at));
    }
    if let Ok(at) = value.parse::<DateTime>() {
        let zoned = zone.to_ambiguous_zoned_datetime(at).compatible().ok()?;
        return Some(Anchor::instant(zoned.timestamp()));
    }
    // NOTE: CDS 3.0.0 draft master06 "Time window and anchor"; a value that reads as no date has no anchor time, so its row is left out.
    let day = value.parse::<Date>().ok()?;
    Anchor::date(day, zone).ok()
}

/// The anchors of one row of `requirement`'s compiled query, whose columns
/// are the composition's uid, its `context/start_time` and the entry.
fn row_anchors(
    requirement: &CompiledRequirement,
    row: &[Box<serde_json::value::RawValue>],
    zone: &TimeZone,
) -> Vec<Anchor> {
    let parse = |cell: Option<&Box<serde_json::value::RawValue>>| {
        cell.and_then(|cell| {
            serde_json::from_str::<Option<Temporal>>(cell.get())
                .ok()
                .flatten()
        })
    };
    let anchor = |temporal: Option<&Temporal>| temporal.and_then(|t| anchor_of(&t.value, zone));
    match requirement.rm_class() {
        "OBSERVATION" | "ACTION" => {
            let Some(entry) = row
                .get(2)
                .and_then(|cell| serde_json::from_str::<EntryTimes>(cell.get()).ok())
            else {
                return Vec::new();
            };
            if requirement.rm_class() == "ACTION" {
                return anchor(entry.time.as_ref()).into_iter().collect();
            }
            let Some(history) = entry.data else {
                return Vec::new();
            };
            match requirement.events() {
                None => anchor(history.origin.as_ref()).into_iter().collect(),
                Some(events) => {
                    let node = events
                        .rsplit_once('[')
                        .and_then(|(_, node)| node.strip_suffix(']'));
                    history
                        .events
                        .iter()
                        .flatten()
                        .filter(|event| {
                            node.is_none() || event.archetype_node_id.as_deref() == node
                        })
                        .filter_map(|event| anchor(event.time.as_ref()))
                        .collect()
                }
            }
        }
        _ => anchor(parse(row.get(1)).as_ref()).into_iter().collect(),
    }
}

/// Returns the anchor of the newest entry among `rows`, the result of
/// `requirement`'s compiled query, read in `zone`; `None` when no row has
/// an anchor time.
///
/// The anchor is the CDS 3.0.0 draft's default (master06, "Time window and
/// anchor"): an `OBSERVATION`'s history `origin`, or each event's `time`
/// when it gives one row per event; an `ACTION`'s `time`; otherwise the
/// composition's `context/start_time`. An entry whose anchor does not read
/// has none and is left out.
#[must_use]
pub fn newest(requirement: &CompiledRequirement, rows: &Rows, zone: &TimeZone) -> Option<Anchor> {
    rows.rows
        .iter()
        .flat_map(|row| row_anchors(requirement, row, zone))
        .filter_map(|anchor| anchor.interval().map(|interval| (interval, anchor)))
        .max_by_key(|((_, latest), _)| *latest)
        .map(|(_, anchor)| anchor)
}

/// Returns the instant after which `newest` has passed `requirement`'s
/// `currency`, measured in `zone`; `None` when the requirement sets no
/// currency or the entry has no anchor time.
///
/// The variable is read again once that instant is past ([`staleness`]
/// then answers [`Staleness::Stale`]).
///
/// # Errors
///
/// Returns [`OutOfRange`] when the anchor plus the currency leaves the
/// range of a date-time.
pub fn stale_at(
    requirement: &CompiledRequirement,
    newest: &Anchor,
    zone: &TimeZone,
) -> Result<Option<Timestamp>, OutOfRange> {
    let (Some(currency), Some((_, latest))) = (requirement.currency(), newest.interval()) else {
        return Ok(None);
    };
    Ok(Some(
        temporal::plus(&latest.to_zoned_datetime(zone.clone()), currency)?.timestamp(),
    ))
}
