// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Durations and the `plus` and `minus` of the CDS 3.0.0 draft's temporal
//! semantics (master05, "Durations" and "Moving a point: plus and minus").
//!
//! A [`Duration`] keeps its calendar components (years, months, weeks,
//! days) apart from its elapsed ones (hours, minutes, seconds), and
//! [`plus`] moves a date-time by them in the four steps the draft fixes:
//! months with the day clamped to the target month, then calendar days,
//! then the civil time of day resolved in the evaluation zone with a gap
//! moving forward and an overlap taking the earlier instant, then the
//! elapsed seconds on the UTC time line.

use jiff::civil::{Date, DateTime};
use jiff::{SignedDuration, Span, ZonedDateTime};
use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;
use openehr_base::v1_3::foundation_types::time::iso8601_duration_impl::DurationDesignator;

/// Why a duration is refused at load (master05, "Durations").
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DurationFault {
    /// The value is no ISO 8601 duration.
    #[error("{0:?} is no ISO 8601 duration")]
    Unparseable(String),
    /// A component other than the seconds carries a fraction.
    #[error("{0:?} has a fraction outside its seconds")]
    FractionOutsideSeconds(String),
    /// The seconds' fraction is finer than a nanosecond.
    #[error("{0:?} has a fraction finer than a nanosecond")]
    FractionTooFine(String),
    /// A component is too large to move a date-time by.
    #[error("{0:?} is out of range")]
    Range(String),
}

/// Why a point cannot be moved.
#[derive(Debug, thiserror::Error)]
#[error("the moved point is out of range")]
pub struct OutOfRange(#[from] jiff::Error);

/// An ISO 8601 duration with its calendar and elapsed components apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Duration {
    negative: bool,
    months: i64,
    days: i64,
    exact: SignedDuration,
}

impl Duration {
    /// The duration `PT0S`.
    pub const ZERO: Self = Self {
        negative: false,
        months: 0,
        days: 0,
        exact: SignedDuration::ZERO,
    };

    /// Reads `value`, refusing what master05 refuses at load.
    ///
    /// # Errors
    ///
    /// Returns a [`DurationFault`] for a value that is no duration, a
    /// fraction outside the seconds, a fraction finer than a nanosecond, or
    /// a component too large to move a date-time by.
    pub fn read(value: &Iso8601Duration) -> Result<Self, DurationFault> {
        let text = || value.value.clone();
        let parts = value
            .parts()
            .ok_or_else(|| DurationFault::Unparseable(text()))?;
        if parts.iter().any(|part| {
            part.designator != DurationDesignator::Seconds && part.text.contains(['.', ','])
        }) {
            return Err(DurationFault::FractionOutsideSeconds(text()));
        }
        let component = |read: Option<u64>| read.and_then(|raw| i64::try_from(raw).ok());
        let nanos = match value.fraction_digits() {
            None => 0,
            Some(digits) if digits.len() > 9 => {
                return Err(DurationFault::FractionTooFine(text()));
            }
            Some(digits) => digits
                .chars()
                .chain(std::iter::repeat('0'))
                .take(9)
                .try_fold(0_i32, |nanos, c| {
                    Some(nanos * 10 + i32::try_from(c.to_digit(10)?).ok()?)
                })
                .ok_or_else(|| DurationFault::Unparseable(text()))?,
        };
        let total = |unit: i64, larger: Option<u64>, smaller: Option<u64>| {
            component(larger)?
                .checked_mul(unit)?
                .checked_add(component(smaller)?)
        };
        let range = || DurationFault::Range(text());
        let months = total(12, value.years(), value.months()).ok_or_else(range)?;
        let days = total(7, value.weeks(), value.days()).ok_or_else(range)?;
        let seconds = total(60, value.hours(), value.minutes())
            .and_then(|minutes| {
                minutes
                    .checked_mul(60)?
                    .checked_add(component(value.seconds())?)
            })
            .ok_or_else(range)?;
        let negative = value
            .is_negative()
            .ok_or_else(|| DurationFault::Unparseable(text()))?;
        Ok(Self {
            negative,
            months,
            days,
            exact: SignedDuration::new(seconds, nanos),
        })
    }

    /// The duration of `months` months and `days` days and no exact part,
    /// as `PnMnD` reads; `None` when either is negative.
    #[must_use]
    pub fn calendar(months: i64, days: i64) -> Option<Self> {
        (months >= 0 && days >= 0).then_some(Self {
            negative: false,
            months,
            days,
            exact: SignedDuration::ZERO,
        })
    }

    /// Returns whether the duration carries a leading minus sign.
    #[must_use]
    pub fn is_negative(&self) -> bool {
        self.negative
    }

    /// Returns `12 × years + months`, unsigned.
    #[must_use]
    pub fn months(&self) -> i64 {
        self.months
    }

    /// Returns `7 × weeks + days`, unsigned.
    #[must_use]
    pub fn days(&self) -> i64 {
        self.days
    }

    /// Returns `3600 × hours + 60 × minutes + seconds`, unsigned.
    #[must_use]
    pub fn exact(&self) -> SignedDuration {
        self.exact
    }

    /// Returns the duration with its sign flipped.
    #[must_use]
    pub fn negated(self) -> Self {
        Self {
            negative: !self.negative,
            ..self
        }
    }

    /// Returns the duration `count` times over, each component multiplied,
    /// or `None` when a component overflows.
    #[must_use]
    pub fn times(self, count: i32) -> Option<Self> {
        Some(Self {
            negative: self.negative,
            months: self.months.checked_mul(i64::from(count))?,
            days: self.days.checked_mul(i64::from(count))?,
            exact: self.exact.checked_mul(count)?,
        })
    }

    /// Returns whether every component is zero.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.months == 0 && self.days == 0 && self.exact.is_zero()
    }

    /// Returns the length of the duration on the UTC time line with a month
    /// of 30 days and a day of 24 hours, for estimating a count only.
    #[must_use]
    pub fn rough_seconds(&self) -> i64 {
        let calendar = self
            .months
            .saturating_mul(30)
            .saturating_add(self.days)
            .saturating_mul(86_400);
        let seconds = calendar.saturating_add(self.exact.as_secs());
        if self.negative { -seconds } else { seconds }
    }
}

/// Moves `t` by `d` (master05, "Moving a point: plus and minus").
///
/// # Errors
///
/// Returns [`OutOfRange`] when a step leaves the range of a date-time.
pub fn plus(t: &ZonedDateTime, d: &Duration) -> Result<ZonedDateTime, OutOfRange> {
    let sign = if d.negative { -1 } else { 1 };
    let date = add_months(t.date(), sign * d.months)?;
    let date = date.checked_add(Span::new().try_days(sign * d.days)?)?;
    // NOTE: CDS draft master05 "Moving a point": `compatible` moves a gap forward and takes the
    // earlier instant of an overlap.
    let joined = t
        .time_zone()
        .to_ambiguous_zoned_datetime(date.to_datetime(t.time()))
        .compatible()?;
    let exact = if d.negative { -d.exact } else { d.exact };
    Ok(joined.checked_add(exact)?)
}

/// Moves `t` back by `d`: `plus(t, -d)`.
///
/// # Errors
///
/// Returns [`OutOfRange`] when a step leaves the range of a date-time.
pub fn minus(t: &ZonedDateTime, d: &Duration) -> Result<ZonedDateTime, OutOfRange> {
    plus(t, &d.negated())
}

/// Moves the date `t` by `d`: its months, then its calendar days.
///
/// `None` when `d` has an elapsed component, which a date is never moved
/// by (master05, "Moving a point: plus and minus").
///
/// # Errors
///
/// Returns [`OutOfRange`] when a step leaves the range of a date.
pub fn plus_date(t: Date, d: &Duration) -> Result<Option<Date>, OutOfRange> {
    if !d.exact.is_zero() {
        return Ok(None);
    }
    let sign = if d.negative { -1 } else { 1 };
    let date = add_months(t, sign * d.months)?;
    Ok(Some(
        date.checked_add(Span::new().try_days(sign * d.days)?)?,
    ))
}

/// Moves the civil date-time `t`, one with no offset, by `d`.
///
/// Its months and calendar days move the civil date, then its elapsed time
/// moves the civil time, with no zone resolution (master05, "Moving a
/// point: plus and minus", step 3).
///
/// # Errors
///
/// Returns [`OutOfRange`] when a step leaves the range of a date-time.
pub fn plus_civil(t: DateTime, d: &Duration) -> Result<DateTime, OutOfRange> {
    let sign = if d.negative { -1 } else { 1 };
    let date = add_months(t.date(), sign * d.months)?;
    let date = date.checked_add(Span::new().try_days(sign * d.days)?)?;
    let exact = if d.negative { -d.exact } else { d.exact };
    Ok(date.to_datetime(t.time()).checked_add(exact)?)
}

/// Adds `months` to the year and month of `date`, keeping its day or the
/// last day of a shorter target month.
fn add_months(date: Date, months: i64) -> Result<Date, OutOfRange> {
    let first = date.first_of_month();
    let target = first.checked_add(Span::new().try_months(months)?)?;
    let day = date.day().min(target.days_in_month());
    Ok(Date::new(target.year(), target.month(), day)?)
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;
    use jiff::{Timestamp, ZonedDateTime};
    use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;

    use super::{Duration, DurationFault, minus, plus};

    fn duration(text: &str) -> Duration {
        Duration::read(&Iso8601Duration {
            value: text.to_owned(),
        })
        .unwrap()
    }

    fn amsterdam(text: &str) -> ZonedDateTime {
        text.parse::<Timestamp>()
            .unwrap()
            .to_zoned_datetime(TimeZone::get("Europe/Amsterdam").unwrap())
    }

    fn at_midnight(date: &str) -> ZonedDateTime {
        date.parse::<jiff::civil::Date>()
            .unwrap()
            .to_zoned_datetime(TimeZone::get("Europe/Amsterdam").unwrap())
            .unwrap()
    }

    #[test]
    fn a_year_from_29_february_lands_on_28_february() {
        let moved = plus(&at_midnight("2024-02-29"), &duration("P1Y")).unwrap();
        assert_eq!("2025-02-28", moved.date().to_string());
    }

    #[test]
    fn a_month_from_31_january_lands_on_the_last_day_of_february() {
        let moved = plus(&at_midnight("2024-01-31"), &duration("P1M")).unwrap();
        assert_eq!("2024-02-29", moved.date().to_string());
    }

    #[test]
    fn a_calendar_day_across_the_spring_change_is_23_hours() {
        let moved = plus(&amsterdam("2026-03-28T12:00:00+01:00"), &duration("P1D")).unwrap();
        assert_eq!(amsterdam("2026-03-29T12:00:00+02:00"), moved);
    }

    #[test]
    fn twenty_four_exact_hours_across_the_spring_change_end_an_hour_later() {
        let moved = plus(&amsterdam("2026-03-28T12:00:00+01:00"), &duration("PT24H")).unwrap();
        assert_eq!(amsterdam("2026-03-29T13:00:00+02:00"), moved);
    }

    #[test]
    fn a_civil_time_in_the_gap_moves_forward_by_the_gap() {
        let moved = plus(&amsterdam("2026-03-28T02:30:00+01:00"), &duration("P1D")).unwrap();
        assert_eq!(amsterdam("2026-03-29T03:30:00+02:00"), moved);
    }

    #[test]
    fn minus_clamps_and_need_not_invert_plus() {
        let moved = minus(&at_midnight("2025-02-28"), &duration("P1M")).unwrap();
        assert_eq!("2025-01-28", moved.date().to_string());
    }

    #[test]
    fn a_negative_duration_moves_back() {
        let moved = plus(&amsterdam("2026-03-31T10:00:00+02:00"), &duration("-P90D")).unwrap();
        assert_eq!(amsterdam("2025-12-31T10:00:00+01:00"), moved);
    }

    #[test]
    fn a_date_moves_by_its_calendar_components_only() {
        let date = |text: &str| text.parse::<jiff::civil::Date>().unwrap();
        assert_eq!(
            Some(date("2025-02-28")),
            super::plus_date(date("2024-02-29"), &duration("P1Y")).unwrap(),
            "no 29 February in 2025"
        );
        assert_eq!(
            Some(date("2024-02-29")),
            super::plus_date(date("2024-01-31"), &duration("P1M")).unwrap(),
            "a leap year"
        );
        assert_eq!(
            None,
            super::plus_date(date("2024-01-31"), &duration("PT1H")).unwrap(),
            "a date is never moved by hours"
        );
    }

    #[test]
    fn a_civil_date_time_moves_with_no_zone() {
        let civil = "2026-03-28T02:30:00"
            .parse::<jiff::civil::DateTime>()
            .unwrap();
        assert_eq!(
            "2026-03-29T02:30:00",
            super::plus_civil(civil, &duration("P1D"))
                .unwrap()
                .to_string(),
            "a civil time stays civil, gap or not"
        );
    }

    #[test]
    fn a_fraction_of_seconds_is_kept() {
        let read = duration("PT1.5S");
        assert_eq!(jiff::SignedDuration::new(1, 500_000_000), read.exact());
    }

    #[test]
    fn a_fraction_outside_the_seconds_is_refused() {
        let refused = Duration::read(&Iso8601Duration {
            value: "P1.5D".to_owned(),
        });
        assert!(
            matches!(
                refused,
                Err(DurationFault::FractionOutsideSeconds(_) | DurationFault::Unparseable(_))
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn a_value_that_is_no_duration_is_refused() {
        let refused = Duration::read(&Iso8601Duration {
            value: "ninety days".to_owned(),
        });
        assert_eq!(
            Err(DurationFault::Unparseable("ninety days".to_owned())),
            refused
        );
    }
}
