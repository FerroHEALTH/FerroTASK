// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! How far a `TASK_REPEAT` section is unrolled (TP §6.2.2.2, §8.1.1).
//!
//! `repeats` bounds the number of iterations, and `period`, when set, spaces
//! their starts out over time (TP §6.2.2.2). The materialiser unrolls a
//! section with a period up to the end of the runtime window, and each
//! window advance unrolls the iterations that come into reach, so an
//! unbounded section holds only the iterations the window has reached
//! (`docs/architecture.md` section 7.2). A section with no period starts
//! each iteration when the one before it ends, at an instant no window can
//! place, so only its next iteration is unrolled ahead (FerroTASK's own
//! design).

use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};
use openehr_base::v1_2::foundation_types::interval::interval::Interval;
use openehr_proc::v1_7::task_planning::definition::task_repeat::TaskRepeat;

use crate::plan::timeline::{TimelineError, span_of};
use crate::plan::window::RuntimeWindow;

/// The iteration bounds and spacing of one repeat section.
#[derive(Debug, Clone)]
pub struct RepeatSchedule {
    least: u32,
    most: Option<u32>,
    period: Option<Span>,
}

/// A `TASK_REPEAT` the materialiser cannot unroll.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum RepeatError {
    /// A bound of `repeats` is negative or past the iterations FerroTASK
    /// counts.
    #[error("repeats bound {value} is not an iteration count")]
    Bound {
        /// The bound as an iteration count.
        value: i64,
        /// Why it is no count.
        #[source]
        source: std::num::TryFromIntError,
    },
    /// The least number of iterations exceeds the most.
    #[error("repeats asks for at least {least} and at most {most} iterations")]
    Inverted {
        /// The least number of iterations.
        least: u32,
        /// The most.
        most: u32,
    },
    /// The period does not read as a positive duration.
    #[error("the repeat period is not a positive duration")]
    Period(#[source] TimelineError),
    /// The period is zero, which spaces nothing out.
    #[error("the repeat period is zero")]
    ZeroPeriod,
    /// An iteration's start lies past the last representable instant.
    #[error("an iteration starts past the last representable instant")]
    OutOfRange(#[source] jiff::Error),
}

impl TryFrom<&TaskRepeat> for RepeatSchedule {
    type Error = RepeatError;

    fn try_from(repeat: &TaskRepeat) -> Result<Self, Self::Error> {
        let (least, most) = match &repeat.repeats {
            Some(repeats) => bounds(repeats)?,
            None => (0, None),
        };
        let period = match &repeat.period {
            Some(period) => {
                let span = span_of(period).map_err(RepeatError::Period)?;
                if span.is_zero() {
                    return Err(RepeatError::ZeroPeriod);
                }
                Some(span)
            }
            None => None,
        };
        Ok(Self {
            least,
            most,
            period,
        })
    }
}

fn bounds(repeats: &Interval<i32>) -> Result<(u32, Option<u32>), RepeatError> {
    let count = |value: i32, shift: i64| {
        let shifted = i64::from(value) + shift;
        u32::try_from(shifted).map_err(|source| RepeatError::Bound {
            value: shifted,
            source,
        })
    };
    let least = match repeats.lower() {
        Some(&lower) if !repeats.lower_unbounded() => {
            count(lower, i64::from(!repeats.lower_included()))?
        }
        _ => 0,
    };
    let most = match repeats.upper() {
        Some(&upper) if !repeats.upper_unbounded() => {
            Some(count(upper, -i64::from(!repeats.upper_included()))?)
        }
        _ => None,
    };
    if let Some(most) = most
        && most < least
    {
        return Err(RepeatError::Inverted { least, most });
    }
    Ok((least, most))
}

impl RepeatSchedule {
    /// Returns the least number of iterations, below which no
    /// `terminate_condition` is consulted (TP §6.2.2.2).
    #[must_use]
    pub fn least(&self) -> u32 {
        self.least
    }

    /// Returns the most iterations, or `None` for an unbounded section.
    #[must_use]
    pub fn most(&self) -> Option<u32> {
        self.most
    }

    /// Returns the planned start of iteration `index`, counted from zero,
    /// for a section entered at `entry`, or `None` when the section has no
    /// period.
    ///
    /// Each start is `entry` plus `index` periods in `zone`, so a period of
    /// months keeps its day of the month across iterations.
    ///
    /// # Errors
    ///
    /// Returns [`RepeatError::OutOfRange`] when the start lies past the last
    /// representable instant.
    pub fn start_of(
        &self,
        index: u32,
        entry: Timestamp,
        zone: &TimeZone,
    ) -> Result<Option<Timestamp>, RepeatError> {
        let Some(period) = self.period else {
            return Ok(None);
        };
        let offset = period
            .checked_mul(i64::from(index))
            .map_err(RepeatError::OutOfRange)?;
        entry
            .to_zoned_datetime(zone.clone())
            .checked_add(offset)
            .map(|start| Some(start.timestamp()))
            .map_err(RepeatError::OutOfRange)
    }

    /// Returns how many iterations a section entered at `entry` holds once
    /// `window` has reached it, given the `unrolled` it holds already.
    ///
    /// With a period and a known entry, every iteration whose start the
    /// window reaches is unrolled, up to the most. With no period, or an
    /// entry no window can place yet, one iteration is unrolled ahead, and
    /// the executor unrolls the next when it can place it. The count never goes
    /// below `unrolled`: a window never takes an iteration back.
    ///
    /// # Errors
    ///
    /// Returns [`RepeatError::OutOfRange`] when a start lies past the last
    /// representable instant.
    pub fn unrolled_through(
        &self,
        entry: Option<Timestamp>,
        zone: &TimeZone,
        window: &RuntimeWindow,
        unrolled: u32,
    ) -> Result<u32, RepeatError> {
        let cap = self.most.unwrap_or(u32::MAX);
        let Some(entry) = entry.filter(|_| self.period.is_some()) else {
            return Ok(unrolled.max(cap.min(1)));
        };
        let mut count = unrolled;
        while count < cap {
            match self.start_of(count, entry, zone)? {
                Some(start) if window.reaches(start) => count = count.saturating_add(1),
                _ => break,
            }
        }
        Ok(count)
    }
}
