// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The time predicate of CDS 3.0.0 draft master06 ("The time predicate")
//! never removes a row whose anchor can lie in the window and is not stale:
//! a property over pseudo-random instants, window offsets, currencies,
//! UTC offsets from -12:00 to +14:00, and complete, date-only and partial
//! anchors.

use ferrotask_engine::retrieve::compile::literals;
use jiff::tz::{Offset, TimeZone};
use jiff::{SignedDuration, Timestamp, ZonedDateTime};

/// A xorshift generator, seeded, so a failure is reproduced.
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A draw in `low..=high`.
    fn between(&mut self, low: i64, high: i64) -> i64 {
        let width = u64::try_from(high - low + 1).unwrap();
        low + i64::try_from(self.next() % width).unwrap()
    }

    fn zone(&mut self) -> TimeZone {
        let quarters = self.between(-48, 56);
        TimeZone::fixed(Offset::from_seconds(i32::try_from(quarters * 900).unwrap()).unwrap())
    }
}

/// One anchor as its text and the instants it can stand for.
struct Anchor {
    text: String,
    earliest: Timestamp,
    latest: Timestamp,
}

/// An anchor at `at` written in `zone` to one of the precisions `day`
/// admits: a complete date-time or a date, and with no full-date
/// constraint also a year and month or a year.
fn anchor(draw: &mut Draw, at: Timestamp, zone: &TimeZone, day: bool) -> Anchor {
    let local = at.to_zoned_datetime(zone.clone());
    let precisions = if day { 2 } else { 4 };
    let whole = |start: ZonedDateTime, end: ZonedDateTime| (start.timestamp(), end.timestamp());
    let date = local.date();
    let (text, (earliest, latest)) = match draw.between(0, precisions - 1) {
        0 => (local.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(), (at, at)),
        1 => (
            date.strftime("%Y-%m-%d").to_string(),
            whole(
                date.to_zoned_datetime(zone.clone()).unwrap(),
                date.tomorrow()
                    .unwrap()
                    .to_zoned_datetime(zone.clone())
                    .unwrap(),
            ),
        ),
        2 => {
            let first = date.first_of_month();
            (
                date.strftime("%Y-%m").to_string(),
                whole(
                    first.to_zoned_datetime(zone.clone()).unwrap(),
                    first
                        .last_of_month()
                        .tomorrow()
                        .unwrap()
                        .to_zoned_datetime(zone.clone())
                        .unwrap(),
                ),
            )
        }
        _ => {
            let first = date.first_of_year();
            (
                date.strftime("%Y").to_string(),
                whole(
                    first.to_zoned_datetime(zone.clone()).unwrap(),
                    first
                        .last_of_year()
                        .tomorrow()
                        .unwrap()
                        .to_zoned_datetime(zone.clone())
                        .unwrap(),
                ),
            )
        }
    };
    Anchor {
        text,
        earliest,
        latest,
    }
}

#[test]
fn the_time_predicate_never_removes_a_row_the_window_and_the_currency_can_keep() {
    let mut draw = Draw(0x9e37_79b9_7f4a_7c15);
    let hour = 3_600_i64;
    for case in 0..20_000 {
        let zone = draw.zone();
        let now = Timestamp::from_second(draw.between(946_684_800, 2_208_988_800))
            .unwrap()
            .to_zoned_datetime(zone.clone());
        let start = (draw.between(0, 3) > 0).then(|| -draw.between(0, 400 * 24) * hour);
        let end = (draw.between(0, 2) == 0).then(|| {
            draw.between(start.map_or(-400 * 24, |start| start.div_euclid(hour)), 48) * hour
        });
        let currency = (draw.between(0, 2) == 0).then(|| draw.between(0, 400 * 24) * hour);
        let shift = |seconds: i64| now.checked_add(SignedDuration::from_secs(seconds)).unwrap();
        let window_lower = start.map(shift);
        let stale = currency.map(|currency| shift(-currency));
        let lower = match (window_lower, stale) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        let upper = shift(end.unwrap_or(0));
        if lower.as_ref().is_some_and(|lower| *lower > upper) {
            continue;
        }
        let day = draw.between(0, 1) == 1;
        let (from, before) = literals(lower.as_ref(), end.map(|_| &upper), day).unwrap();
        let span_low = lower
            .as_ref()
            .map_or(upper.timestamp().as_second() - 800 * 24 * hour, |l| {
                l.timestamp().as_second()
            });
        let at = Timestamp::from_second(draw.between(
            span_low - 4 * 24 * hour,
            upper.timestamp().as_second() + 4 * 24 * hour,
        ))
        .unwrap();
        let written_in = draw.zone();
        let written = anchor(&mut draw, at, &written_in, day);
        let can_keep = lower
            .as_ref()
            .is_none_or(|lower| written.latest >= lower.timestamp())
            && written.earliest <= upper.timestamp();
        if !can_keep {
            continue;
        }
        let removed = from
            .as_deref()
            .is_some_and(|from| written.text.as_str() < from)
            || before
                .as_deref()
                .is_some_and(|before| written.text.as_str() >= before);
        assert!(
            !removed,
            "case {case}: anchor {} between {lower:?} and {upper}, literals {from:?} and {before:?}",
            written.text
        );
    }
}
