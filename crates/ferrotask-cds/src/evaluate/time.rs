// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The temporal semantics of CDS 3.0.0 draft master05: dates and
//! date-times read as the interval of complete values they cover ("Partial
//! dates and times"), compared on the UTC time line or the calendar, moved
//! by `plus` and `minus`, measured by the `*_between` functions and by
//! `elapsed`, and related by the interval relations.

use ferrotask_engine::temporal::{self, Duration};
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::{Offset, TimeZone};
use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;
use openehr_lang::v1_1::el::value::ElValue;

use crate::evaluate::value::{rm_class, rm_text};

/// The evaluation's instant and zone (master05, "The time model").
#[derive(Debug, Clone)]
pub(crate) struct Clock {
    /// The evaluation instant in the evaluation zone.
    pub(crate) now: ZonedDateTime,
}

impl Clock {
    /// Returns the evaluation zone.
    pub(crate) fn zone(&self) -> &TimeZone {
        self.now.time_zone()
    }

    /// Returns `today()`, the calendar date of `now()` in the zone.
    pub(crate) fn today(&self) -> Date {
        self.now.date()
    }
}

/// A date-time as written: its civil value and its offset, when it has one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Moment {
    civil: DateTime,
    offset: Option<Offset>,
}

impl Moment {
    /// The instant: with an offset, that instant; without, the civil value
    /// read in the evaluation zone (master05, "The time model").
    fn instant(self, clock: &Clock) -> Option<Timestamp> {
        match self.offset {
            Some(offset) => offset.to_timestamp(self.civil).ok(),
            None => clock
                .zone()
                .to_ambiguous_timestamp(self.civil)
                .compatible()
                .ok(),
        }
    }
}

/// A temporal value as the interval of the complete values it covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Point {
    /// A date, from its first to its last covered day.
    Date {
        /// The first day covered.
        first: Date,
        /// The last day covered.
        last: Date,
    },
    /// A date-time, from its first to its last covered moment.
    DateTime {
        /// The first moment covered.
        first: Moment,
        /// The last moment covered.
        last: Moment,
        /// Whether a seconds component was written.
        complete: bool,
    },
}

/// What kind of temporal value a function was given, so its result is of
/// the type of its first temporal argument (master04).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `Iso8601_date`.
    Date,
    /// `Iso8601_date_time`.
    DateTime,
    /// `DV_DATE`.
    DvDate,
    /// `DV_DATE_TIME`.
    DvDateTime,
}

impl Point {
    /// Reads a temporal value: a date or date-time, or a `DV_DATE` or
    /// `DV_DATE_TIME` by its `value`.
    pub(crate) fn of(value: &ElValue) -> Option<(Self, Kind)> {
        match value {
            ElValue::Date(text) => Some((date(text)?, Kind::Date)),
            ElValue::DateTime(text) => Some((date_time(text)?, Kind::DateTime)),
            ElValue::Object(_) => match rm_class(value)? {
                "DV_DATE" => Some((date(rm_text(value, "value")?)?, Kind::DvDate)),
                "DV_DATE_TIME" => Some((date_time(rm_text(value, "value")?)?, Kind::DvDateTime)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether the value is complete: one day, or a date-time to the second.
    fn is_complete(self) -> bool {
        match self {
            Self::Date { first, last } => first == last,
            Self::DateTime { complete, .. } => complete,
        }
    }

    /// The two ends of the covered interval as complete points.
    fn ends(self) -> [Self; 2] {
        match self {
            Self::Date { first, last } => [
                Self::Date { first, last: first },
                Self::Date { first: last, last },
            ],
            Self::DateTime { first, last, .. } => [
                Self::DateTime {
                    first,
                    last: first,
                    complete: true,
                },
                Self::DateTime {
                    first: last,
                    last,
                    complete: true,
                },
            ],
        }
    }

    /// The covered interval on one line: days for a date, instants for a
    /// date-time; `None` for a date-time outside the range.
    fn span(self, clock: &Clock) -> Option<Span> {
        match self {
            Self::Date { first, last } => Some(Span::Days(first, last)),
            Self::DateTime { first, last, .. } => {
                Some(Span::Instants(first.instant(clock)?, last.instant(clock)?))
            }
        }
    }
}

/// A covered interval on its line.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Span {
    Days(Date, Date),
    Instants(Timestamp, Timestamp),
}

/// Reads an ISO 8601 date, complete or reduced to a month or a year.
pub(crate) fn date(text: &str) -> Option<Point> {
    let mut parts = text.split('-');
    let year: i16 = parts.next()?.parse().ok()?;
    let month: Option<i8> = parts.next().map(str::parse).transpose().ok()?;
    let day: Option<i8> = parts.next().map(str::parse).transpose().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let (first, last) = match (month, day) {
        (Some(month), Some(day)) => {
            let d = Date::new(year, month, day).ok()?;
            (d, d)
        }
        (Some(month), None) => {
            let first = Date::new(year, month, 1).ok()?;
            (first, first.last_of_month())
        }
        (None, None) => (Date::new(year, 1, 1).ok()?, Date::new(year, 12, 31).ok()?),
        (None, Some(_)) => return None,
    };
    Some(Point::Date { first, last })
}

/// Reads an ISO 8601 date-time with a complete date, its time reduced to
/// hours or minutes or given to the second or a fraction, with an offset or
/// with none.
pub(crate) fn date_time(text: &str) -> Option<Point> {
    let (day, rest) = text.split_once('T')?;
    let Point::Date { first: day, last } = date(day)? else {
        return None;
    };
    if day != last {
        return None;
    }
    let (clock, offset) = split_offset(rest)?;
    let mut fields = clock.split(':');
    let hour: i8 = fields.next()?.parse().ok()?;
    let minute: Option<i8> = fields.next().map(str::parse).transpose().ok()?;
    let second = fields.next();
    if fields.next().is_some() {
        return None;
    }
    let (start, end, complete) = match (minute, second) {
        (None, None) => (
            Time::new(hour, 0, 0, 0).ok()?,
            Time::new(hour, 59, 59, 999_999_999).ok()?,
            false,
        ),
        (Some(minute), None) => (
            Time::new(hour, minute, 0, 0).ok()?,
            Time::new(hour, minute, 59, 999_999_999).ok()?,
            false,
        ),
        (Some(minute), Some(second)) => {
            let at: Time = format!("{hour:02}:{minute:02}:{second}").parse().ok()?;
            (at, at, true)
        }
        (None, Some(_)) => return None,
    };
    Some(Point::DateTime {
        first: Moment {
            civil: day.to_datetime(start),
            offset,
        },
        last: Moment {
            civil: day.to_datetime(end),
            offset,
        },
        complete,
    })
}

/// The offset a complete date-time is written with, `None` when it has
/// none or is no complete date-time.
pub(crate) fn written_offset(text: &str) -> Option<Offset> {
    match date_time(text)? {
        Point::DateTime {
            first,
            complete: true,
            ..
        } => first.offset,
        _ => None,
    }
}

/// Splits the time of day from its offset: `Z`, `±hh:mm`, `±hhmm`, `±hh`.
fn split_offset(rest: &str) -> Option<(&str, Option<Offset>)> {
    if let Some(clock) = rest.strip_suffix('Z') {
        return Some((clock, Some(Offset::UTC)));
    }
    let Some(at) = rest.rfind(['+', '-']) else {
        return Some((rest, None));
    };
    let (clock, offset) = rest.split_at_checked(at)?;
    let sign: i32 = if offset.starts_with('-') { -1 } else { 1 };
    let digits: String = offset.chars().filter(char::is_ascii_digit).collect();
    let hours: i32 = digits.get(..2)?.parse().ok()?;
    let minutes: i32 = digits
        .get(2..)
        .filter(|m| !m.is_empty())
        .map_or(Ok(0), str::parse)
        .ok()?;
    let seconds = sign * (hours * 3600 + minutes * 60);
    Some((clock, Some(Offset::from_seconds(seconds).ok()?)))
}

/// A three-valued truth: `None` is unknown.
pub(crate) type Truth = Option<bool>;

/// A relational operator on two temporal values (master05, "Partial dates
/// and times").
pub(crate) fn relate(function: &str, a: Point, b: Point, clock: &Clock) -> Truth {
    let (sa, sb) = (a.span(clock)?, b.span(clock)?);
    let (a1, a2, b1, b2) = match (sa, sb) {
        (Span::Days(a1, a2), Span::Days(b1, b2)) => {
            (Line::Day(a1), Line::Day(a2), Line::Day(b1), Line::Day(b2))
        }
        (Span::Instants(a1, a2), Span::Instants(b1, b2)) => (
            Line::Instant(a1),
            Line::Instant(a2),
            Line::Instant(b1),
            Line::Instant(b2),
        ),
        _ => return None,
    };
    let decide = |holds: bool, fails: bool| {
        if holds {
            Some(true)
        } else if fails {
            Some(false)
        } else {
            None
        }
    };
    match function {
        "less_than" => decide(a2 < b1, a1 >= b2),
        "less_than_or_equal" => decide(a2 <= b1, a1 > b2),
        "greater_than" => decide(a1 > b2, a2 <= b1),
        "greater_than_or_equal" => decide(a1 >= b2, a2 < b1),
        "equal" | "not_equal" => {
            let equal = decide(
                a.is_complete() && b.is_complete() && a1 == b1 && a2 == b2,
                a2 < b1 || b2 < a1,
            );
            if function == "equal" {
                equal
            } else {
                equal.map(|e| !e)
            }
        }
        _ => None,
    }
}

/// A point on a covered interval's line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Line {
    Day(Date),
    Instant(Timestamp),
}

/// Reads a duration value: an ISO 8601 duration or a `DV_DURATION`.
pub(crate) fn duration(value: &ElValue) -> Option<Duration> {
    let text = match value {
        ElValue::Duration(text) => text.as_str(),
        ElValue::Object(_) if rm_class(value) == Some("DV_DURATION") => rm_text(value, "value")?,
        _ => return None,
    };
    Duration::read(&Iso8601Duration {
        value: text.to_owned(),
    })
    .ok()
}

/// `plus(t, d)` of a complete point; `None`, unknown, for a partial point,
/// a date moved by an elapsed component, or a result out of range.
pub(crate) fn plus(t: Point, d: &Duration, clock: &Clock) -> Option<Point> {
    if !t.is_complete() {
        // NOTE: CDS master05, "Partial dates and times": the two ends of a partial point
        // move to two different points, so the result is unknown.
        return None;
    }
    match t {
        Point::Date { first, .. } => {
            let moved = temporal::plus_date(first, d).ok()??;
            Some(Point::Date {
                first: moved,
                last: moved,
            })
        }
        Point::DateTime { first, .. } => {
            let moment = match first.offset {
                Some(_) => {
                    let zoned = first
                        .instant(clock)?
                        .to_zoned_datetime(clock.zone().clone());
                    let moved = temporal::plus(&zoned, d).ok()?;
                    Moment {
                        civil: moved.datetime(),
                        offset: Some(moved.offset()),
                    }
                }
                None => Moment {
                    civil: temporal::plus_civil(first.civil, d).ok()?,
                    offset: None,
                },
            };
            Some(Point::DateTime {
                first: moment,
                last: moment,
                complete: true,
            })
        }
    }
}

/// The written form of a complete point.
pub(crate) fn written(point: Point) -> String {
    match point {
        Point::Date { first, .. } => first.to_string(),
        Point::DateTime { first, .. } => match first.offset {
            Some(offset) => match offset.to_timestamp(first.civil) {
                Ok(at) => at.display_with_offset(offset).to_string(),
                Err(_) => first.civil.to_string(),
            },
            None => first.civil.to_string(),
        },
    }
}

/// The value of a moved point, of the kind of the point it moved.
#[expect(
    clippy::disallowed_types,
    reason = "an RM value is read by attribute name from its canonical ITS-JSON, the seam to openehr-rm"
)]
pub(crate) fn value(point: Point, kind: Kind) -> ElValue {
    let text = written(point);
    match kind {
        Kind::Date => ElValue::Date(text),
        Kind::DateTime => ElValue::DateTime(text),
        Kind::DvDate | Kind::DvDateTime => {
            let class = if kind == Kind::DvDate {
                "DV_DATE"
            } else {
                "DV_DATE_TIME"
            };
            let json = serde_json::json!({ "_type": class, "value": text });
            crate::evaluate::value::rm_object(&json).unwrap_or(ElValue::String(text))
        }
    }
}

/// A calendar unit of the `*_between` functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unit {
    /// `years_between`.
    Years,
    /// `months_between`.
    Months,
    /// `weeks_between`.
    Weeks,
    /// `days_between`.
    Days,
}

/// `U_between(a, b)` (master05, "Differences"), at both ends of each
/// partial value; unknown when the ends disagree.
pub(crate) fn between(unit: Unit, a: Point, b: Point, clock: &Clock) -> Option<i64> {
    agree(a, b, |a, b| between_complete(unit, a, b, clock))
}

/// Computes `f` at each combination of the ends of `a` and `b`, giving its
/// result when every combination agrees (master05, "Partial dates and
/// times").
fn agree<T: PartialEq>(a: Point, b: Point, f: impl Fn(Point, Point) -> Option<T>) -> Option<T> {
    let mut found: Option<T> = None;
    for x in a.ends() {
        for y in b.ends() {
            let result = f(x, y)?;
            match &found {
                Some(seen) if *seen != result => return None,
                Some(_) => {}
                None => found = Some(result),
            }
        }
    }
    found
}

/// `U_between` of two complete points.
fn between_complete(unit: Unit, a: Point, b: Point, clock: &Clock) -> Option<i64> {
    let order = relate("less_than", b, a, clock)?;
    if order {
        return between_complete(unit, b, a, clock).map(|n| -n);
    }
    let step = |n: i64| -> Option<Duration> {
        match unit {
            Unit::Years => Duration::calendar(n.checked_mul(12)?, 0),
            Unit::Months => Duration::calendar(n, 0),
            Unit::Weeks => Duration::calendar(0, n.checked_mul(7)?),
            Unit::Days => Duration::calendar(0, n),
        }
    };
    let not_after = |n: i64| -> Option<bool> {
        let moved = plus(a, &step(n)?, clock)?;
        relate("less_than_or_equal", moved, b, clock)
    };
    let estimate = estimate(unit, a, b)?;
    let mut n = estimate.max(0);
    // NOTE: CDS master05, "Differences": the greatest n for which `plus(a, n U)` is not
    // after `b`; the civil estimate is off by at most one step either way.
    while n > 0 && !not_after(n)? {
        n -= 1;
    }
    while not_after(n + 1)? {
        n += 1;
    }
    Some(n)
}

/// The civil estimate of a difference, from the calendar fields.
fn estimate(unit: Unit, a: Point, b: Point) -> Option<i64> {
    let (da, db) = match (a, b) {
        (Point::Date { first: a, .. }, Point::Date { first: b, .. }) => (a, b),
        (Point::DateTime { first: a, .. }, Point::DateTime { first: b, .. }) => {
            (a.civil.date(), b.civil.date())
        }
        _ => return None,
    };
    let months = (i64::from(db.year()) - i64::from(da.year())) * 12 + i64::from(db.month())
        - i64::from(da.month());
    let days = i64::from(da.until(db).ok()?.get_days());
    Some(match unit {
        Unit::Years => months.div_euclid(12) - 1,
        Unit::Months => months - 1,
        Unit::Weeks => days.div_euclid(7) - 1,
        Unit::Days => days - 1,
    })
}

/// The elapsed time from `a` to `b`, two date-times; unknown at a partial
/// value whose ends disagree.
pub(crate) fn elapsed(a: Point, b: Point, clock: &Clock) -> Option<SignedDuration> {
    agree(a, b, |a, b| match (a.span(clock)?, b.span(clock)?) {
        (Span::Instants(a, _), Span::Instants(b, _)) => b.duration_since(a).into(),
        _ => None,
    })
}

/// The written form of an elapsed time as a duration in seconds (master05,
/// "Differences": `elapsed`).
pub(crate) fn elapsed_text(elapsed: SignedDuration) -> String {
    let sign = if elapsed.is_negative() { "-" } else { "" };
    let elapsed = elapsed.abs();
    let nanos = elapsed.subsec_nanos();
    if nanos == 0 {
        format!("{sign}PT{}S", elapsed.as_secs())
    } else {
        let fraction = format!("{nanos:09}");
        format!(
            "{sign}PT{}.{}S",
            elapsed.as_secs(),
            fraction.trim_end_matches('0')
        )
    }
}

/// `date_of(t)`: the calendar date of a date-time in the evaluation zone.
pub(crate) fn date_of(t: Point, clock: &Clock) -> Option<Point> {
    let Point::DateTime { first, last, .. } = t else {
        return None;
    };
    let day = |moment: Moment| -> Option<Date> {
        Some(
            moment
                .instant(clock)?
                .to_zoned_datetime(clock.zone().clone())
                .date(),
        )
    };
    let (first, last) = (day(first)?, day(last)?);
    (first == last).then_some(Point::Date { first, last })
}

/// The calendar date a birth records (master05, "Calendar age"): a date as
/// it is, a date-time's civil date in its own offset or as written.
pub(crate) fn birth_date(t: Point) -> Point {
    match t {
        Point::Date { .. } => t,
        Point::DateTime { first, last, .. } => Point::Date {
            first: first.civil.date(),
            last: last.civil.date(),
        },
    }
}

/// `today()` as a point.
pub(crate) fn today(clock: &Clock) -> Point {
    let day = clock.today();
    Point::Date {
        first: day,
        last: day,
    }
}

/// `now()` as a point, with the offset of the zone at the instant.
pub(crate) fn now(clock: &Clock) -> Point {
    let moment = Moment {
        civil: clock.now.datetime(),
        offset: Some(clock.now.offset()),
    };
    Point::DateTime {
        first: moment,
        last: moment,
        complete: true,
    }
}

/// The first and last instants a date-time covers.
pub(crate) fn instants(t: Point, clock: &Clock) -> Option<(Timestamp, Timestamp)> {
    match t.span(clock)? {
        Span::Instants(first, last) => Some((first, last)),
        Span::Days(..) => None,
    }
}

/// Whether `t` is a date (`true`) or a date-time (`false`).
pub(crate) fn is_date(t: Point) -> bool {
    matches!(t, Point::Date { .. })
}

/// The next day, for the normal form of a discrete interval (master05,
/// "Intervals and relations").
pub(crate) fn shift_day(t: Point, days: i64) -> Option<Point> {
    let Point::Date { first, last } = t else {
        return None;
    };
    let span = jiff::Span::new().try_days(days).ok()?;
    Some(Point::Date {
        first: first.checked_add(span).ok()?,
        last: last.checked_add(span).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use jiff::tz::TimeZone;

    use super::{Clock, Unit, between, date, date_time, plus, relate, written};

    fn clock(at: &str) -> Clock {
        Clock {
            now: at
                .parse::<Timestamp>()
                .unwrap()
                .to_zoned_datetime(TimeZone::get("Europe/Amsterdam").unwrap()),
        }
    }

    fn duration(text: &str) -> ferrotask_engine::temporal::Duration {
        super::duration(&openehr_lang::v1_1::el::value::ElValue::Duration(
            text.to_owned(),
        ))
        .unwrap()
    }

    #[test]
    fn the_plus_table_of_master05_holds() {
        let clock = clock("2026-03-31T10:00:00+02:00");
        let cases = [
            ("2024-02-29", "P1Y", "2025-02-28"),
            ("2024-01-31", "P1M", "2024-02-29"),
            (
                "2026-03-28T12:00:00+01:00",
                "P1D",
                "2026-03-29T12:00:00+02:00",
            ),
            (
                "2026-03-28T12:00:00+01:00",
                "PT24H",
                "2026-03-29T13:00:00+02:00",
            ),
            (
                "2026-03-28T02:30:00+01:00",
                "P1D",
                "2026-03-29T03:30:00+02:00",
            ),
        ];
        for (t, d, expected) in cases {
            let point = date(t).or_else(|| date_time(t)).unwrap();
            let moved = plus(point, &duration(d), &clock).unwrap();
            assert_eq!(expected, written(moved), "plus({t}, {d})");
        }
    }

    #[test]
    fn age_turns_on_the_birthday_and_on_28_february_for_a_leap_birth() {
        let clock = clock("2025-06-15T09:00:00+02:00");
        let years =
            |a: &str, b: &str| between(Unit::Years, date(a).unwrap(), date(b).unwrap(), &clock);
        assert_eq!(
            Some(64),
            years("1960-06-15", "2025-06-14"),
            "the day before"
        );
        assert_eq!(Some(65), years("1960-06-15", "2025-06-15"), "the birthday");
        assert_eq!(Some(65), years("2008-02-29", "2073-02-28"), "28 February");
        assert_eq!(Some(64), years("2008-02-29", "2073-02-27"), "before it");
        assert_eq!(Some(-65), years("2025-06-15", "1960-06-15"), "reversed");
    }

    #[test]
    fn a_partial_date_compares_as_unknown_inside_its_uncertainty() {
        let clock = clock("2026-03-31T10:00:00+02:00");
        let year = date("2014").unwrap();
        assert_eq!(
            None,
            relate("less_than", year, date("2014-06-01").unwrap(), &clock),
            "inside"
        );
        assert_eq!(
            Some(true),
            relate("less_than", year, date("2015-01-01").unwrap(), &clock),
            "after"
        );
        assert_eq!(
            Some(false),
            relate("equal", year, date("2015-01-01").unwrap(), &clock),
            "disjoint"
        );
        assert_eq!(
            None,
            relate("equal", year, date("2014-03-01").unwrap(), &clock),
            "within"
        );
        assert_eq!(
            None,
            between(Unit::Years, year, date("2020-06-01").unwrap(), &clock),
            "the ends give 6 and 5"
        );
    }

    #[test]
    fn calendar_months_and_days_follow_plus() {
        let clock = clock("2026-03-31T10:00:00+02:00");
        let months =
            |a: &str, b: &str| between(Unit::Months, date(a).unwrap(), date(b).unwrap(), &clock);
        assert_eq!(
            Some(0),
            months("2025-01-31", "2025-02-27"),
            "short of a month"
        );
        assert_eq!(
            Some(1),
            months("2025-01-31", "2025-02-28"),
            "clamped month end"
        );
        let days = between(
            Unit::Days,
            date_time("2026-03-28T12:00:00+01:00").unwrap(),
            date_time("2026-03-29T11:00:00+02:00").unwrap(),
            &clock,
        );
        assert_eq!(
            Some(0),
            days,
            "23 hours across the change is short of a day at noon"
        );
    }
}
