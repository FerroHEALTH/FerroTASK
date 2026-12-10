// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Durations in the `duration` grammar of the CDS 3.0.0 draft.
//!
//! The grammar (masterA, Durations) is ISO 8601-1 extended form with the
//! ISO 8601-2 leading sign; the least length of a difference is what
//! `TIME_WINDOW`'s `Ordered` invariant reads (master06).

/// A signed duration by its designated components.
/// Every component is held as a binary64 value, exact for the integers a
/// duration's designators carry.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Duration {
    /// Years and months, as months.
    pub months: f64,
    /// Weeks and days, as days.
    pub days: f64,
    /// Hours.
    pub hours: f64,
    /// Minutes.
    pub minutes: f64,
    /// Seconds, with their fraction.
    pub seconds: f64,
}

impl Duration {
    /// Reads `text` by the `duration` rule, or returns `None` when it does not
    /// match: designators at most once each, in order, and a fraction only on
    /// seconds.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (sign, rest) = match text.strip_prefix('-') {
            Some(rest) => (-1.0, rest),
            None => (1.0, text),
        };
        let rest = rest.strip_prefix('P')?;
        let (date, time) = match rest.split_once('T') {
            Some((date, time)) => (date, Some(time)),
            None => (rest, None),
        };
        let mut out = Self::default();
        let mut any = false;
        let mut order = 0;
        for (number, designator) in components(date)? {
            let rank = match designator {
                'Y' => 1,
                'M' => 2,
                'W' => 3,
                'D' => 4,
                _ => return None,
            };
            if rank <= order || number.contains('.') {
                return None;
            }
            order = rank;
            let n = f64::from(number.parse::<u32>().ok()?);
            match designator {
                'Y' => out.months += n * 12.0,
                'M' => out.months += n,
                'W' => out.days += n * 7.0,
                _ => out.days += n,
            }
            any = true;
        }
        if let Some(time) = time {
            let mut order = 0;
            let parts = components(time)?;
            if parts.is_empty() {
                return None;
            }
            for (number, designator) in parts {
                let rank = match designator {
                    'H' => 1,
                    'M' => 2,
                    'S' => 3,
                    _ => return None,
                };
                if rank <= order || (designator != 'S' && number.contains('.')) {
                    return None;
                }
                order = rank;
                match designator {
                    'H' => out.hours = f64::from(number.parse::<u32>().ok()?),
                    'M' => out.minutes = f64::from(number.parse::<u32>().ok()?),
                    _ => out.seconds = number.parse().ok()?,
                }
                any = true;
            }
        }
        any.then(|| out.scaled(sign))
    }

    fn scaled(self, sign: f64) -> Self {
        Self {
            months: self.months * sign,
            days: self.days * sign,
            hours: self.hours * sign,
            minutes: self.minutes * sign,
            seconds: self.seconds * sign,
        }
    }

    /// Returns the least length in seconds that `self` minus `other` can
    /// have, counting a positive month as 28 days and a negative one as 31,
    /// a positive day as 23 hours and a negative one as 25 (master06,
    /// `TIME_WINDOW` `Ordered`).
    #[must_use]
    pub fn least_length_minus(&self, other: &Self) -> f64 {
        let months = self.months - other.months;
        let days = self.days - other.days;
        let month_days = if months >= 0.0 { 28.0 } else { 31.0 };
        let total_days = months * month_days + days;
        let day_hours = if total_days >= 0.0 { 23.0 } else { 25.0 };
        let hours = total_days * day_hours + (self.hours - other.hours);
        let minutes = hours * 60.0 + (self.minutes - other.minutes);
        let whole = minutes * 60.0;
        whole + (self.seconds - other.seconds)
    }
}

/// Splits `number designator` pairs, or returns `None` on a stray character.
fn components(text: &str) -> Option<Vec<(&str, char)>> {
    let mut out = Vec::new();
    let mut start = 0;
    for (index, c) in text.char_indices() {
        if c.is_ascii_digit() || c == '.' {
            continue;
        }
        let number = text.get(start..index)?;
        let canonical = !number.is_empty()
            && (number == "0" || !number.starts_with('0') || number.starts_with("0."));
        if !canonical || number.ends_with('.') {
            return None;
        }
        out.push((number, c));
        start = index + c.len_utf8();
    }
    (start == text.len()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::Duration;

    #[test]
    fn durations_read_by_the_grammar() {
        let d = Duration::parse("-P1Y2M3W4DT5H6M7.5S").expect("valid");
        assert_eq!(
            [d.months, d.days, d.hours, d.minutes].map(|x| x.to_string()),
            ["-14", "-25", "-5", "-6"]
        );
        assert!((d.seconds + 7.5).abs() < f64::EPSILON);
        for bad in ["P", "PT", "1Y", "P1M1Y", "P1.5D", "PT1.5H", "P01D", "P1D2"] {
            assert!(Duration::parse(bad).is_none(), "{bad} should not read");
        }
    }

    #[test]
    fn the_window_examples_of_master06_hold() {
        let length = |start: &str, end: &str| {
            Duration::parse(end)
                .expect("end")
                .least_length_minus(&Duration::parse(start).expect("start"))
        };
        assert!(length("-P1M", "-P20D") >= 0.0);
        assert!(length("-P1M", "-P30D") < 0.0);
    }
}
