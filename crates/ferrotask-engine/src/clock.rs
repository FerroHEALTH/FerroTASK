// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The clock port: the one source of time the engine reads.
//!
//! An evaluation reads `$currentDateTime` from the [`Clock`] its caller
//! injects, and nothing else, so the same program, inputs and instant give
//! the same outputs and trace on any day (`docs/architecture.md` section
//! 6.6). The server injects a clock over its configured time zone; a test
//! injects a fixed one.

use jiff::ZonedDateTime;

/// The instant an evaluation runs at, injected by its caller.
pub trait Clock {
    /// Returns the current instant in the deployment's time zone.
    fn now(&self) -> ZonedDateTime;
}

/// A clock that always answers the same instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixedClock {
    instant: ZonedDateTime,
}

impl FixedClock {
    /// Creates a clock that answers `instant` on every read.
    #[must_use]
    pub fn new(instant: ZonedDateTime) -> Self {
        Self { instant }
    }
}

impl Clock for FixedClock {
    fn now(&self) -> ZonedDateTime {
        self.instant.clone()
    }
}

#[cfg(test)]
mod tests {
    use jiff::{Timestamp, tz::TimeZone};

    use super::{Clock, FixedClock};

    #[test]
    fn a_fixed_clock_answers_its_instant_on_every_read() {
        let instant = Timestamp::from_second(1_574_895_600)
            .unwrap()
            .to_zoned_datetime(TimeZone::fixed(jiff::tz::offset(1)));
        let clock = FixedClock::new(instant.clone());
        assert_eq!(instant, clock.now(), "the first read is the instant");
        assert_eq!(instant, clock.now(), "a second read is the same instant");
    }
}
