// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Plan time to clock time: the instant a `TIMELINE_MOMENT` names once its
//! origin is known (TP §6.9.2.1, §8.1.2).
//!
//! Durations and clock times are read in the deployment's time zone
//! (`docs/architecture.md` sections 7.5 and 25.3): a duration of days moves
//! the calendar day, a local time that falls in a daylight-saving gap moves
//! forward by the gap, and one that falls in an overlap takes its first
//! occurrence.

use std::collections::BTreeMap;

use jiff::civil::{DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};
use openehr_base::v1_2::foundation_types::time::iso8601_duration::Iso8601Duration;
use openehr_base::v1_2::foundation_types::time::iso8601_time::Iso8601Time;
use openehr_proc::v1_7::task_planning::definition::plan_time_origin::PlanTimeOrigin;
use openehr_proc::v1_7::task_planning::definition::time_specifier::TimeSpecifier;
use openehr_proc::v1_7::task_planning::definition::timeline_moment::TimelineMoment;

/// The instants each `PLAN_TIME_ORIGIN` names for one moment.
///
/// The work plan's and the task plan's origins are their activation. A
/// repeat section's origin is the entry into its iteration, known once the
/// iteration is materialised with a start (TP §6.9.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Origins {
    /// The work plan's activation, the default origin.
    pub work_plan: Timestamp,
    /// The activation of the task plan holding the moment.
    pub task_plan: Timestamp,
    /// The entry into the innermost repeat section holding the moment.
    pub inner_repeat: Option<Timestamp>,
    /// The entry into the outermost repeat section holding the moment.
    pub outer_repeat: Option<Timestamp>,
}

/// The deployment's mapping from each `CUSTOMARY_TIME` term to the local
/// time its interval starts at.
///
/// TP §6.9.2.1 leaves the resolution of a term such as "morning" to the
/// execution system, and fires the event "at the earliest time of the
/// interval". FerroTASK resolves it through this table, keyed by the term's
/// terminology id and code (`docs/architecture.md` section 7.5, FerroTASK's
/// own design).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomaryTimes {
    starts: BTreeMap<(String, String), Time>,
}

impl CustomaryTimes {
    /// Maps the term `code` of `terminology` to the local time its interval
    /// starts at, replacing any earlier entry for the term.
    #[must_use]
    pub fn with(mut self, terminology: &str, code: &str, start: Time) -> Self {
        self.starts
            .insert((terminology.to_owned(), code.to_owned()), start);
        self
    }

    fn start_of(&self, terminology: &str, code: &str) -> Option<Time> {
        self.starts
            .get(&(terminology.to_owned(), code.to_owned()))
            .copied()
    }
}

/// A `TIMELINE_MOMENT` that does not resolve to an instant.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum TimelineError {
    /// Neither `timeline_offset` nor `fixed_time` is set, which TP §6.9.2.1
    /// calls "not considered meaningful".
    #[error("a TIMELINE_MOMENT sets neither timeline_offset nor fixed_time (TP §6.9.2.1)")]
    NotMeaningful,
    /// The `timeline_origin` value is none of the four `PLAN_TIME_ORIGIN`
    /// codes.
    #[error("timeline_origin {0} is no PLAN_TIME_ORIGIN code")]
    UnknownOrigin(i32),
    /// The origin is a repeat section the moment does not sit in, or whose
    /// entry is not yet known.
    #[error("the moment's {origin} origin is not known")]
    OriginUnknown {
        /// The origin named.
        origin: &'static str,
    },
    /// The offset is not an ISO 8601 duration FerroTASK reads.
    #[error("timeline_offset {value:?} is not an ISO 8601 duration")]
    Duration {
        /// The value as written.
        value: String,
        /// Why it does not read.
        #[source]
        source: jiff::Error,
    },
    /// The offset is negative, a point before its own origin.
    #[error("timeline_offset {0:?} is negative")]
    NegativeOffset(String),
    /// The clock time is not an ISO 8601 time of day.
    #[error("fixed_time {value:?} is not an ISO 8601 time of day")]
    ClockTime {
        /// The value as written.
        value: String,
        /// Why it does not read.
        #[source]
        source: jiff::Error,
    },
    /// The clock time names a zone of its own; every clock time is read in
    /// the deployment's zone.
    #[error("fixed_time {0:?} names a zone; clock times are read in the deployment's zone")]
    ZonedClockTime(String),
    /// The customary time's term is not in the deployment's table.
    #[error("customary time {terminology}::{code} is not mapped by the deployment")]
    UnmappedCustomaryTime {
        /// The term's terminology id.
        terminology: String,
        /// The term's code.
        code: String,
    },
    /// The instant lies past the range the clock can name.
    #[error("the moment lies past the last representable instant")]
    OutOfRange(#[source] jiff::Error),
}

/// Returns the instant `moment` names, from the origin it selects in
/// `origins`, read in `zone`.
///
/// The offset, when set, is added to the origin first. A fixed time then
/// selects "the first moment at which the time occurs during the day, after
/// any offset has elapsed", that point itself included; with no offset, the
/// first occurrence from the origin (TP §6.9.2.1).
///
/// # Errors
///
/// Returns a [`TimelineError`] when the moment sets neither attribute, names
/// an unknown or unknown-yet origin, carries an offset or a clock time
/// FerroTASK does not read, or names a customary term `customary` does not
/// map.
pub fn resolve(
    moment: &TimelineMoment,
    origins: &Origins,
    zone: &TimeZone,
    customary: &CustomaryTimes,
) -> Result<Timestamp, TimelineError> {
    if moment.timeline_offset.is_none() && moment.fixed_time.is_none() {
        return Err(TimelineError::NotMeaningful);
    }
    let origin = origin_of(moment.timeline_origin, origins)?;
    let mut point = origin.to_zoned_datetime(zone.clone());
    if let Some(offset) = &moment.timeline_offset {
        let span = span_of(offset)?;
        point = point.checked_add(span).map_err(TimelineError::OutOfRange)?;
    }
    let Some(fixed) = &moment.fixed_time else {
        return Ok(point.timestamp());
    };
    let time = time_of(fixed, customary)?;
    let today = point
        .date()
        .to_datetime(time)
        .to_zoned_datetime(zone.clone())
        .map_err(TimelineError::OutOfRange)?;
    if today.timestamp() >= point.timestamp() {
        return Ok(today.timestamp());
    }
    let tomorrow = point
        .date()
        .tomorrow()
        .map_err(TimelineError::OutOfRange)?
        .to_datetime(time)
        .to_zoned_datetime(zone.clone())
        .map_err(TimelineError::OutOfRange)?;
    Ok(tomorrow.timestamp())
}

fn origin_of(
    origin: Option<PlanTimeOrigin>,
    origins: &Origins,
) -> Result<Timestamp, TimelineError> {
    match origin.unwrap_or(PlanTimeOrigin::CurrentWorkPlan) {
        PlanTimeOrigin::CurrentWorkPlan => Ok(origins.work_plan),
        PlanTimeOrigin::CurrentTaskPlan => Ok(origins.task_plan),
        PlanTimeOrigin::InnerRepeatSection => {
            origins.inner_repeat.ok_or(TimelineError::OriginUnknown {
                origin: "inner repeat section",
            })
        }
        PlanTimeOrigin::OuterRepeatSection => {
            origins.outer_repeat.ok_or(TimelineError::OriginUnknown {
                origin: "outer repeat section",
            })
        }
        PlanTimeOrigin::Other(code) => Err(TimelineError::UnknownOrigin(code)),
    }
}

/// Reads a non-negative ISO 8601 duration as a calendar span.
///
/// # Errors
///
/// Returns [`TimelineError::Duration`] for a value that does not parse and
/// [`TimelineError::NegativeOffset`] for a negative one.
pub(crate) fn span_of(duration: &Iso8601Duration) -> Result<Span, TimelineError> {
    let span: Span = duration
        .value
        .parse()
        .map_err(|source| TimelineError::Duration {
            value: duration.value.clone(),
            source,
        })?;
    if span.is_negative() {
        return Err(TimelineError::NegativeOffset(duration.value.clone()));
    }
    Ok(span)
}

fn time_of(fixed: &TimeSpecifier, customary: &CustomaryTimes) -> Result<Time, TimelineError> {
    match fixed {
        TimeSpecifier::ClockTime(clock) => clock_time(&clock.time),
        TimeSpecifier::CustomaryTime(term) => {
            let code = &term.time.defining_code;
            customary
                .start_of(&code.terminology_id.value, &code.code_string)
                .ok_or_else(|| TimelineError::UnmappedCustomaryTime {
                    terminology: code.terminology_id.value.clone(),
                    code: code.code_string.clone(),
                })
        }
    }
}

fn clock_time(time: &Iso8601Time) -> Result<Time, TimelineError> {
    if time.timezone().is_some() {
        return Err(TimelineError::ZonedClockTime(time.value.clone()));
    }
    time.value
        .parse()
        .map_err(|source| TimelineError::ClockTime {
            value: time.value.clone(),
            source,
        })
}

/// Reads a `CALENDAR_EVENT` time: an instant when it names its offset,
/// otherwise a local date and time read in `zone` (section 7.5).
///
/// # Errors
///
/// Returns the parse failure of a value that is neither.
pub(crate) fn calendar_instant(value: &str, zone: &TimeZone) -> Result<Timestamp, jiff::Error> {
    // NOTE: section 7.5: a calendar time with no offset is local to the deployment's zone.
    if let Ok(instant) = value.parse::<Timestamp>() {
        return Ok(instant);
    }
    let local: DateTime = value.parse()?;
    Ok(local.to_zoned_datetime(zone.clone())?.timestamp())
}
