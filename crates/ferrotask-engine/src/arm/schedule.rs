// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A calendar schedule, the periodic (HL7 PIVL) form of a
//! `DV_PERIODIC_TIME_SPECIFICATION`, read in the execution's zone (PROC
//! 2.0.0 draft, `CLOCK_EVENT` and `REPEAT_SPEC`).
//!
//! The schedule's instants are its phase's start moved by whole periods,
//! `plus(phase, n × period)` for `n = 0, 1, ...`, so a period of `P1D`
//! keeps the civil time of day across a daylight saving change and
//! `PT12H` keeps 12 hours on the UTC time line. The phase is the low bound
//! of the PIVL's phase interval, a civil date-time read in the zone;
//! FerroTASK's own reading of the RM's "phase" for an engine that needs
//! instants.

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;
use openehr_rm::v1_2::data_types::time_specification::dv_periodic_time_specification::DvPeriodicTimeSpecification;

use crate::temporal::{self, Duration, DurationFault};

/// Why a schedule cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ScheduleFault {
    /// The value is not in the periodic (PIVL) form (`Inv_periodic_schedule`).
    #[error("the schedule is not in the periodic (PIVL) form")]
    NotPeriodic,
    /// The value names no phase, so its instants cannot be computed.
    #[error("the schedule names no phase")]
    NoPhase,
    /// The phase's low bound is no date-time.
    #[error("the schedule's phase {0:?} is no date-time")]
    Phase(String),
    /// The value names no period.
    #[error("the schedule names no period")]
    NoPeriod,
    /// The period is no duration.
    #[error("the schedule's period is no duration")]
    Period(#[source] DurationFault),
    /// The period is not positive.
    #[error("the schedule's period is not positive")]
    NotPositive,
    /// An instant is out of range.
    #[error("a schedule instant is out of range")]
    Range,
}

/// A periodic schedule read in a zone.
#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    phase: ZonedDateTime,
    period: Duration,
}

/// The most steps a search takes past its estimate; a period whose
/// instants move this far from their estimate is out of range.
const STEPS: i32 = 64;

impl Schedule {
    /// Reads `spec` in `zone`.
    ///
    /// # Errors
    ///
    /// Returns a [`ScheduleFault`] for a value not in the PIVL form, with no
    /// phase or period, with a phase that is no date-time, or with a period
    /// that is no positive duration.
    pub fn read(
        spec: &DvPeriodicTimeSpecification,
        zone: &TimeZone,
    ) -> Result<Self, ScheduleFault> {
        if spec.value.formalism != "HL7:PIVL" {
            return Err(ScheduleFault::NotPeriodic);
        }
        let value = spec.value.value.trim();
        let phase = value
            .strip_prefix('[')
            .and_then(|rest| rest.split([';', ']']).next())
            .map(str::trim)
            .filter(|low| !low.is_empty())
            .ok_or(ScheduleFault::NoPhase)?;
        let civil = civil(phase).ok_or_else(|| ScheduleFault::Phase(phase.to_owned()))?;
        let phase = zone
            .to_ambiguous_zoned_datetime(civil)
            .compatible()
            .map_err(|_range| ScheduleFault::Range)?;
        let period = spec.period().ok_or(ScheduleFault::NoPeriod)?;
        let period = Duration::read(&Iso8601Duration {
            value: period.value,
        })
        .map_err(ScheduleFault::Period)?;
        if period.is_negative() || period.rough_seconds() <= 0 {
            return Err(ScheduleFault::NotPositive);
        }
        Ok(Self { phase, period })
    }

    /// The `n`th instant, `plus(phase, n × period)`.
    fn nth(&self, n: i32) -> Result<Timestamp, ScheduleFault> {
        let step = self.period.times(n).ok_or(ScheduleFault::Range)?;
        temporal::plus(&self.phase, &step)
            .map(|moved| moved.timestamp())
            .map_err(|_range| ScheduleFault::Range)
    }

    /// The index of the first instant for which `after` holds, the
    /// instants increasing.
    fn first(
        &self,
        after: impl Fn(Timestamp) -> bool,
        near: Timestamp,
    ) -> Result<i32, ScheduleFault> {
        let span = near
            .as_second()
            .saturating_sub(self.phase.timestamp().as_second());
        let estimate = span.div_euclid(self.period.rough_seconds().max(1));
        let mut n = i32::try_from(estimate.saturating_sub(2).max(0))
            .map_err(|_big| ScheduleFault::Range)?;
        for _ in 0..STEPS {
            if n > 0 && after(self.nth(n - 1)?) {
                n -= 1;
            } else if !after(self.nth(n)?) {
                n = n.checked_add(1).ok_or(ScheduleFault::Range)?;
            } else {
                return Ok(n);
            }
        }
        Err(ScheduleFault::Range)
    }

    /// The first instant after `t`: the next 08:00 round after an item was
    /// reached (`CLOCK_EVENT`).
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleFault::Range`] for an instant out of range.
    pub fn next_after(&self, t: Timestamp) -> Result<Timestamp, ScheduleFault> {
        let n = self.first(|instant| instant > t, t)?;
        self.nth(n)
    }

    /// The first instant at or after `t`.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleFault::Range`] for an instant out of range.
    pub fn at_or_after(&self, t: Timestamp) -> Result<Timestamp, ScheduleFault> {
        let n = self.first(|instant| instant >= t, t)?;
        self.nth(n)
    }

    /// Every instant at or after `from` and before `until`, in order.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleFault::Range`] for an instant out of range.
    pub fn between(
        &self,
        from: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<Timestamp>, ScheduleFault> {
        let mut n = self.first(|instant| instant >= from, from)?;
        let mut instants = Vec::new();
        loop {
            let instant = self.nth(n)?;
            if instant >= until {
                return Ok(instants);
            }
            instants.push(instant);
            n = n.checked_add(1).ok_or(ScheduleFault::Range)?;
        }
    }
}

/// Reads an HL7 TS date-time, `YYYYMMDD` with an optional `T` and `HH`,
/// `HHMM` or `HHMMSS`, as a civil date-time.
fn civil(text: &str) -> Option<DateTime> {
    let digits: String = text.chars().filter(|c| *c != 'T').collect();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let field = |from: usize, to: usize| -> Option<i16> { digits.get(from..to)?.parse().ok() };
    let (hour, minute, second) = match digits.len() {
        8 => (0, 0, 0),
        10 => (field(8, 10)?, 0, 0),
        12 => (field(8, 10)?, field(10, 12)?, 0),
        14 => (field(8, 10)?, field(10, 12)?, field(12, 14)?),
        _ => return None,
    };
    let date = jiff::civil::Date::new(
        field(0, 4)?,
        i8::try_from(field(4, 6)?).ok()?,
        i8::try_from(field(6, 8)?).ok()?,
    )
    .ok()?;
    let time = jiff::civil::Time::new(
        i8::try_from(hour).ok()?,
        i8::try_from(minute).ok()?,
        i8::try_from(second).ok()?,
        0,
    )
    .ok()?;
    Some(date.to_datetime(time))
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use jiff::tz::TimeZone;
    use openehr_rm::v1_2::data_types::encapsulated::dv_parsable::DvParsable;
    use openehr_rm::v1_2::data_types::time_specification::dv_periodic_time_specification::DvPeriodicTimeSpecification;

    use super::{Schedule, ScheduleFault};

    fn schedule(formalism: &str, value: &str) -> Result<Schedule, ScheduleFault> {
        Schedule::read(
            &DvPeriodicTimeSpecification {
                value: DvParsable {
                    charset: None,
                    language: None,
                    value: value.to_owned(),
                    formalism: formalism.to_owned(),
                },
            },
            &TimeZone::get("Europe/Amsterdam").unwrap(),
        )
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn a_daily_round_keeps_its_civil_time_across_both_changes() {
        let daily = schedule("HL7:PIVL", "[20000101T0800;20000101T0815]/(1d)").unwrap();
        assert_eq!(
            at("2027-03-28T06:00:00Z"),
            daily.next_after(at("2027-03-27T08:00:00Z")).unwrap(),
            "08:00 CEST"
        );
        assert_eq!(
            at("2027-10-31T07:00:00Z"),
            daily.next_after(at("2027-10-30T07:00:00Z")).unwrap(),
            "08:00 CET"
        );
    }

    #[test]
    fn the_next_instant_is_strictly_after_and_at_or_after_includes_it() {
        let daily = schedule("HL7:PIVL", "[200001010800]/(1d)").unwrap();
        let eight = at("2027-06-01T06:00:00Z");
        assert_eq!(at("2027-06-02T06:00:00Z"), daily.next_after(eight).unwrap());
        assert_eq!(eight, daily.at_or_after(eight).unwrap());
    }

    #[test]
    fn the_instants_between_two_instants_are_listed_in_order() {
        let twice = schedule("HL7:PIVL", "[20270601T0800]/(12h)").unwrap();
        assert_eq!(
            vec![at("2027-06-01T18:00:00Z"), at("2027-06-02T06:00:00Z")],
            twice
                .between(at("2027-06-01T07:00:00Z"), at("2027-06-02T06:00:01Z"))
                .unwrap()
        );
    }

    #[test]
    fn an_event_related_schedule_is_refused() {
        assert_eq!(
            Err(ScheduleFault::NotPeriodic),
            schedule("HL7:EIVL", "AC").map(|_| ())
        );
    }

    #[test]
    fn a_schedule_without_a_phase_or_a_period_is_refused() {
        assert_eq!(
            Err(ScheduleFault::NoPhase),
            schedule("HL7:PIVL", "/(1d)").map(|_| ())
        );
        assert_eq!(
            Err(ScheduleFault::NoPeriod),
            schedule("HL7:PIVL", "[20000101T0800]").map(|_| ())
        );
    }
}
