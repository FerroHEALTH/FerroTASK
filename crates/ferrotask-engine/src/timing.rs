// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! When a timer is due: clock times in the deployment's zone, customary
//! times through the deployment's table, and the global work plan timeout
//! (`docs/architecture.md` sections 7.5 and 25.3).
//!
//! A clock time is a [`LocalTime`]: the local time, its recurrence and the
//! IANA zone it was read in, stored with the timer so a later zone change
//! applies to new timers only. A local time in a daylight-saving gap moves
//! forward by the gap, and one in an overlap takes its first occurrence. A
//! [`DeploymentTiming`] holds what an artefact's deployment record sets for
//! time: the global work plan timeout, mandatory with no default (patched TP
//! §6.9.5), and the customary time table, which must map every term an
//! artefact uses (TP §6.9.2.1).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use jiff::civil::{DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, Timestamp, ZonedDateTime};
use serde::Deserialize;

/// A timing value that cannot be computed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TimingError {
    /// A local time is to be read with no deployment zone set (section 25.3,
    /// owner decision 16).
    #[error("a local time needs the deployment's time zone, and none is set")]
    NoZone,
    /// The zone carries no IANA name, so it cannot be stored with the timer.
    #[error("the time zone has no IANA name")]
    UnnamedZone,
    /// The recurrence is not a positive span.
    #[error("the recurrence is not a positive span")]
    Recurrence,
    /// The instant is outside the supported range.
    #[error("the instant is out of range")]
    Range(#[source] jiff::Error),
}

/// A clock time read in the zone it was created with (section 25.3).
#[derive(Debug, Clone)]
pub struct LocalTime {
    zone: TimeZone,
    zone_name: String,
    local: DateTime,
    recurrence: Option<Span>,
}

impl LocalTime {
    /// A local time read in the deployment's zone `zone`, repeating every
    /// `recurrence` when one is given.
    ///
    /// # Errors
    ///
    /// Returns [`TimingError::NoZone`] when no zone is set,
    /// [`TimingError::UnnamedZone`] for a zone with no IANA name and
    /// [`TimingError::Recurrence`] for a recurrence that is not positive.
    pub fn new(
        zone: Option<&TimeZone>,
        local: DateTime,
        recurrence: Option<Span>,
    ) -> Result<Self, TimingError> {
        let zone = zone.ok_or(TimingError::NoZone)?;
        let zone_name = zone.iana_name().ok_or(TimingError::UnnamedZone)?.to_owned();
        if recurrence.is_some_and(|span| !span.is_positive()) {
            return Err(TimingError::Recurrence);
        }
        Ok(Self {
            zone: zone.clone(),
            zone_name,
            local,
            recurrence,
        })
    }

    /// The IANA name of the zone the local time is read in.
    #[must_use]
    pub fn zone_name(&self) -> &str {
        &self.zone_name
    }

    /// The local time.
    #[must_use]
    pub const fn local(&self) -> DateTime {
        self.local
    }

    /// The recurrence.
    #[must_use]
    pub const fn recurrence(&self) -> Option<Span> {
        self.recurrence
    }

    /// The instant of the first occurrence.
    ///
    /// # Errors
    ///
    /// Returns [`TimingError::Range`] for an instant out of range.
    pub fn first(&self) -> Result<Timestamp, TimingError> {
        self.at(self.local)
    }

    /// The instant of the first occurrence after `after`, recomputed per
    /// occurrence in local time, or `None` for a local time that does not
    /// repeat and whose one occurrence is not after `after`.
    ///
    /// # Errors
    ///
    /// Returns [`TimingError::Range`] for an instant out of range.
    pub fn next_after(&self, after: Timestamp) -> Result<Option<Timestamp>, TimingError> {
        let mut local = self.local;
        loop {
            let instant = self.at(local)?;
            if instant > after {
                return Ok(Some(instant));
            }
            let Some(step) = self.recurrence else {
                return Ok(None);
            };
            local = local.checked_add(step).map_err(TimingError::Range)?;
        }
    }

    /// The instant of `local` in the zone: a gap moves forward by the gap,
    /// an overlap takes the first occurrence (section 25.3).
    fn at(&self, local: DateTime) -> Result<Timestamp, TimingError> {
        let zoned: ZonedDateTime = self
            .zone
            .to_ambiguous_zoned_datetime(local)
            .compatible()
            .map_err(TimingError::Range)?;
        Ok(zoned.timestamp())
    }
}

/// A coded term of a `CUSTOMARY_TIME.time` (TP §6.9.2.1), written
/// `<terminology>::<code>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CodedTerm {
    terminology: String,
    code: String,
}

impl CodedTerm {
    /// The term `code` of `terminology`, or `None` when either is empty.
    #[must_use]
    pub fn new(terminology: &str, code: &str) -> Option<Self> {
        (!terminology.is_empty() && !code.is_empty()).then(|| Self {
            terminology: terminology.to_owned(),
            code: code.to_owned(),
        })
    }
}

impl fmt::Display for CodedTerm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}::{}", self.terminology, self.code)
    }
}

impl FromStr for CodedTerm {
    type Err = DeploymentRefusal;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.split_once("::")
            .and_then(|(terminology, code)| Self::new(terminology, code))
            .ok_or_else(|| DeploymentRefusal::Term(text.to_owned()))
    }
}

/// A local interval a customary time resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalInterval {
    /// The earliest time of the interval, at which the event fires.
    pub start: Time,
    /// The end of the interval.
    pub end: Time,
}

/// Why a deployment record's timing is refused.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DeploymentRefusal {
    /// The record sets no global work plan timeout (patched TP §6.9.5).
    #[error("the deployment sets no global work plan timeout")]
    NoGlobalTimeout,
    /// The global timeout is no ISO 8601 duration.
    #[error("the global work plan timeout {text:?} is no duration")]
    GlobalTimeout {
        /// The value as written.
        text: String,
        /// Why it does not read as a duration.
        #[source]
        source: jiff::Error,
    },
    /// The global timeout is not positive.
    #[error("the global work plan timeout {0:?} is not positive")]
    GlobalTimeoutNotPositive(String),
    /// A customary time key is no `<terminology>::<code>` term.
    #[error("the customary time key {0:?} is no coded term")]
    Term(String),
    /// A customary time's start or end is no local time.
    #[error("the customary time {key} has a malformed interval")]
    Interval {
        /// The customary time key.
        key: String,
        /// Why the time does not read.
        #[source]
        source: jiff::Error,
    },
    /// A customary time's interval ends before it starts.
    #[error("the customary time {0} ends before it starts")]
    IntervalOrder(String),
    /// The artefact uses customary times the table does not map (TP
    /// §6.9.2.1).
    #[error("the deployment maps no interval for {}", list(.0))]
    Unmapped(Vec<CodedTerm>),
}

fn list(terms: &[CodedTerm]) -> String {
    terms
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The time an artefact's deployment record sets (sections 7.5 and 8.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeploymentTiming {
    global_timeout: SignedDuration,
    customary: BTreeMap<CodedTerm, LocalInterval>,
}

/// The `timing` member of a deployment record's settings, as written.
///
/// The global work plan timeout is an ISO 8601 duration such as `PT72H`,
/// and each key of the customary time table, `<terminology>::<code>`, maps
/// to a local `start` and `end` time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimingSettings {
    /// The global work plan timeout.
    pub global_timeout: Option<String>,
    /// The customary time table.
    #[serde(default)]
    pub customary_times: BTreeMap<String, IntervalSettings>,
}

/// A customary time's interval, as written.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntervalSettings {
    /// The local start time.
    pub start: String,
    /// The local end time.
    pub end: String,
}

impl DeploymentTiming {
    /// Reads the `timing` member of a deployment record, `None` when the
    /// record has none.
    ///
    /// # Errors
    ///
    /// Returns [`DeploymentRefusal::NoGlobalTimeout`] when the record sets
    /// no global timeout, and the other refusals for a value that does not
    /// read. A record so refused is not executed.
    pub fn from_settings(timing: Option<&TimingSettings>) -> Result<Self, DeploymentRefusal> {
        let timing = timing.ok_or(DeploymentRefusal::NoGlobalTimeout)?;
        let text = timing
            .global_timeout
            .as_deref()
            .ok_or(DeploymentRefusal::NoGlobalTimeout)?;
        let global_timeout: SignedDuration =
            text.parse()
                .map_err(|source| DeploymentRefusal::GlobalTimeout {
                    text: text.to_owned(),
                    source,
                })?;
        if !global_timeout.is_positive() {
            return Err(DeploymentRefusal::GlobalTimeoutNotPositive(text.to_owned()));
        }
        let mut customary = BTreeMap::new();
        for (key, interval) in &timing.customary_times {
            let term: CodedTerm = key.parse()?;
            let read = |text: &str| {
                text.parse::<Time>()
                    .map_err(|source| DeploymentRefusal::Interval {
                        key: key.clone(),
                        source,
                    })
            };
            let start = read(&interval.start)?;
            let end = read(&interval.end)?;
            if end <= start {
                return Err(DeploymentRefusal::IntervalOrder(key.clone()));
            }
            customary.insert(term, LocalInterval { start, end });
        }
        Ok(Self {
            global_timeout,
            customary,
        })
    }

    /// The global work plan timeout.
    #[must_use]
    pub const fn global_timeout(&self) -> SignedDuration {
        self.global_timeout
    }

    /// The due instant of the global timeout of an instance activated at
    /// `activation`, computed once at activation (section 7.5).
    ///
    /// # Errors
    ///
    /// Returns [`TimingError::Range`] for an instant out of range.
    pub fn global_due(&self, activation: Timestamp) -> Result<Timestamp, TimingError> {
        activation
            .checked_add(self.global_timeout)
            .map_err(TimingError::Range)
    }

    /// Refuses an artefact that uses a customary time the table does not
    /// map, naming every unmapped term (TP §6.9.2.1).
    ///
    /// # Errors
    ///
    /// Returns [`DeploymentRefusal::Unmapped`] with the unmapped terms in
    /// order.
    pub fn check_terms<'a>(
        &self,
        used: impl IntoIterator<Item = &'a CodedTerm>,
    ) -> Result<(), DeploymentRefusal> {
        let unmapped: BTreeSet<&CodedTerm> = used
            .into_iter()
            .filter(|term| !self.customary.contains_key(*term))
            .collect();
        if unmapped.is_empty() {
            Ok(())
        } else {
            Err(DeploymentRefusal::Unmapped(
                unmapped.into_iter().cloned().collect(),
            ))
        }
    }

    /// The time a customary time fires at on `date`: "at the earliest time
    /// of the interval" (TP §6.9.2.1), read as a local time in `zone`.
    ///
    /// # Errors
    ///
    /// Returns [`CustomaryError::Unmapped`] for a term the table does not
    /// map, and [`CustomaryError::Timing`] when the local time cannot be
    /// read in `zone`.
    pub fn customary_time(
        &self,
        term: &CodedTerm,
        date: jiff::civil::Date,
        zone: Option<&TimeZone>,
    ) -> Result<LocalTime, CustomaryError> {
        let interval = self
            .customary
            .get(term)
            .ok_or_else(|| CustomaryError::Unmapped(term.clone()))?;
        LocalTime::new(zone, date.to_datetime(interval.start), None).map_err(CustomaryError::Timing)
    }
}

/// What a `TASK_REPEAT.terminate_condition` event stands at before a
/// further repetition (TP §6.2.5.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminateEvent {
    /// A `STATE_TRIGGER`, whose expression is evaluated before each further
    /// repetition: true, false, or unknown (`None`).
    StateTrigger(Option<bool>),
    /// Any other plan event, such as a timer or a notification, and whether
    /// it has occurred.
    Occurrence(bool),
}

/// Whether a repeat goes on to a further repetition.
///
/// A repeat with no terminate condition goes on. A `STATE_TRIGGER` stops it
/// only when its expression evaluates true, so an unknown evaluation lets
/// it go on; any other event stops it once it has occurred.
#[must_use]
// NOTE: FerroTASK #60: TP §6.2.5.8 says what the test means only for an event with an expression.
pub const fn repeat_goes_on(terminate: Option<TerminateEvent>) -> bool {
    !matches!(
        terminate,
        Some(TerminateEvent::StateTrigger(Some(true)) | TerminateEvent::Occurrence(true))
    )
}

/// A customary time that cannot be resolved.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CustomaryError {
    /// The deployment maps no interval for the term.
    #[error("the deployment maps no interval for {0}")]
    Unmapped(CodedTerm),
    /// The interval's start cannot be read as a local time.
    #[error(transparent)]
    Timing(TimingError),
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use jiff::tz::TimeZone;
    use jiff::{Timestamp, ToSpan};

    use super::{
        CodedTerm, DeploymentRefusal, DeploymentTiming, LocalTime, TerminateEvent, TimingError,
        TimingSettings, repeat_goes_on,
    };

    fn settings(json: &str) -> TimingSettings {
        serde_json::from_str(json).unwrap()
    }

    fn amsterdam() -> TimeZone {
        TimeZone::get("Europe/Amsterdam").unwrap()
    }

    #[test]
    fn a_local_time_in_a_spring_forward_gap_moves_forward_by_the_gap() {
        let local =
            LocalTime::new(Some(&amsterdam()), date(2027, 3, 28).at(2, 30, 0, 0), None).unwrap();
        let expected: Timestamp = "2027-03-28T01:30:00Z".parse().unwrap();
        assert_eq!(
            expected,
            local.first().unwrap(),
            "02:30 fires at 03:30 CEST"
        );
    }

    #[test]
    fn a_local_time_in_an_autumn_overlap_takes_its_first_occurrence() {
        let local =
            LocalTime::new(Some(&amsterdam()), date(2027, 10, 31).at(2, 30, 0, 0), None).unwrap();
        let expected: Timestamp = "2027-10-31T00:30:00Z".parse().unwrap();
        assert_eq!(
            expected,
            local.first().unwrap(),
            "02:30 CEST, before the clocks go back"
        );
    }

    #[test]
    fn a_daily_local_time_is_recomputed_per_occurrence_across_both_transitions() {
        let daily = LocalTime::new(
            Some(&amsterdam()),
            date(2027, 3, 27).at(8, 0, 0, 0),
            Some(1.day()),
        )
        .unwrap();
        let before: Timestamp = "2027-03-27T07:00:00Z".parse().unwrap();
        let after_spring: Timestamp = "2027-03-28T06:00:00Z".parse().unwrap();
        assert_eq!(
            Some(after_spring),
            daily.next_after(before).unwrap(),
            "08:00 CEST"
        );
        let october = LocalTime::new(
            Some(&amsterdam()),
            date(2027, 10, 30).at(8, 0, 0, 0),
            Some(1.day()),
        )
        .unwrap();
        let saturday: Timestamp = "2027-10-30T06:00:00Z".parse().unwrap();
        let sunday: Timestamp = "2027-10-31T07:00:00Z".parse().unwrap();
        assert_eq!(
            Some(sunday),
            october.next_after(saturday).unwrap(),
            "08:00 CET"
        );
    }

    #[test]
    fn a_timer_keeps_the_zone_it_was_created_with() {
        let created =
            LocalTime::new(Some(&amsterdam()), date(2027, 6, 1).at(9, 0, 0, 0), None).unwrap();
        assert_eq!("Europe/Amsterdam", created.zone_name());
        let expected: Timestamp = "2027-06-01T07:00:00Z".parse().unwrap();
        assert_eq!(
            expected,
            created.first().unwrap(),
            "read in its own stored zone"
        );
    }

    #[test]
    fn a_local_time_with_no_zone_set_is_refused() {
        let refused = LocalTime::new(None, date(2027, 6, 1).at(9, 0, 0, 0), None).unwrap_err();
        assert!(matches!(refused, TimingError::NoZone), "{refused:?}");
    }

    #[test]
    fn a_one_off_local_time_has_no_occurrence_after_itself() {
        let once =
            LocalTime::new(Some(&amsterdam()), date(2027, 6, 1).at(9, 0, 0, 0), None).unwrap();
        let later: Timestamp = "2027-06-02T00:00:00Z".parse().unwrap();
        assert_eq!(None, once.next_after(later).unwrap());
    }

    #[test]
    fn a_deployment_without_a_global_timeout_is_refused() {
        assert!(matches!(
            DeploymentTiming::from_settings(None),
            Err(DeploymentRefusal::NoGlobalTimeout)
        ));
        for written in ["{}", r#"{"customary_times": {}}"#] {
            assert!(
                matches!(
                    DeploymentTiming::from_settings(Some(&settings(written))),
                    Err(DeploymentRefusal::NoGlobalTimeout)
                ),
                "{written}"
            );
        }
    }

    #[test]
    fn a_global_timeout_that_is_no_duration_is_refused() {
        let written = settings(r#"{"global_timeout": "tomorrow"}"#);
        assert!(matches!(
            DeploymentTiming::from_settings(Some(&written)),
            Err(DeploymentRefusal::GlobalTimeout { text, .. }) if text == "tomorrow"
        ));
    }

    #[test]
    fn a_global_timeout_that_is_not_positive_is_refused() {
        for timeout in ["PT0S", "-PT1H"] {
            let written = settings(&format!(r#"{{"global_timeout": "{timeout}"}}"#));
            assert!(
                matches!(
                    DeploymentTiming::from_settings(Some(&written)),
                    Err(DeploymentRefusal::GlobalTimeoutNotPositive(text)) if text == timeout
                ),
                "{timeout}"
            );
        }
    }

    #[test]
    fn the_global_timeout_runs_from_activation() {
        let timing =
            DeploymentTiming::from_settings(Some(&settings(r#"{"global_timeout": "PT72H"}"#)))
                .unwrap();
        let activation: Timestamp = "2027-01-04T09:00:00Z".parse().unwrap();
        let due: Timestamp = "2027-01-07T09:00:00Z".parse().unwrap();
        assert_eq!(due, timing.global_due(activation).unwrap());
    }

    #[test]
    fn an_unknown_timing_member_is_refused() {
        let read = serde_json::from_str::<TimingSettings>(
            r#"{"global_timeout": "PT1H", "default_timeout": "PT1H"}"#,
        );
        assert!(
            read.is_err(),
            "a second timeout member is no member of the form"
        );
    }

    fn with_morning() -> DeploymentTiming {
        DeploymentTiming::from_settings(Some(&settings(
            r#"{"global_timeout": "PT72H",
                "customary_times": {"local::at0001": {"start": "07:00", "end": "11:00"}}}"#,
        )))
        .unwrap()
    }

    #[test]
    fn an_artefact_using_an_unmapped_customary_time_is_refused() {
        let morning = CodedTerm::new("local", "at0001").unwrap();
        let evening = CodedTerm::new("local", "at0002").unwrap();
        let timing = with_morning();
        assert!(timing.check_terms([&morning]).is_ok());
        assert!(matches!(
            timing.check_terms([&morning, &evening, &evening]),
            Err(DeploymentRefusal::Unmapped(terms)) if terms == [evening.clone()]
        ));
    }

    #[test]
    fn a_customary_time_fires_at_the_start_of_its_interval() {
        let morning = CodedTerm::new("local", "at0001").unwrap();
        let fires = with_morning()
            .customary_time(&morning, date(2027, 6, 1), Some(&amsterdam()))
            .unwrap();
        let expected: Timestamp = "2027-06-01T05:00:00Z".parse().unwrap();
        assert_eq!(expected, fires.first().unwrap(), "07:00 CEST");
    }

    #[test]
    fn a_customary_interval_that_ends_before_it_starts_is_refused() {
        let written = settings(
            r#"{"global_timeout": "PT1H",
                "customary_times": {"local::at0001": {"start": "11:00", "end": "07:00"}}}"#,
        );
        assert!(matches!(
            DeploymentTiming::from_settings(Some(&written)),
            Err(DeploymentRefusal::IntervalOrder(key)) if key == "local::at0001"
        ));
    }

    #[test]
    fn a_customary_time_key_that_is_no_coded_term_is_refused() {
        let written = settings(
            r#"{"global_timeout": "PT1H",
                "customary_times": {"morning": {"start": "07:00", "end": "11:00"}}}"#,
        );
        assert!(matches!(
            DeploymentTiming::from_settings(Some(&written)),
            Err(DeploymentRefusal::Term(key)) if key == "morning"
        ));
    }

    #[test]
    fn a_state_trigger_stops_a_repeat_only_when_its_expression_holds() {
        assert!(repeat_goes_on(Some(TerminateEvent::StateTrigger(Some(
            false
        )))));
        assert!(
            repeat_goes_on(Some(TerminateEvent::StateTrigger(None))),
            "unknown is not true"
        );
        assert!(!repeat_goes_on(Some(TerminateEvent::StateTrigger(Some(
            true
        )))));
    }

    #[test]
    fn any_other_terminate_event_stops_a_repeat_once_it_has_occurred() {
        assert!(repeat_goes_on(Some(TerminateEvent::Occurrence(false))));
        assert!(!repeat_goes_on(Some(TerminateEvent::Occurrence(true))));
    }

    #[test]
    fn a_repeat_with_no_terminate_condition_goes_on() {
        assert!(repeat_goes_on(None));
    }
}
