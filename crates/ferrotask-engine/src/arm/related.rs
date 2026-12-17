// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Relative timing: the `earliest_start` and `due_time` a `RELATED_TIMING`
//! gives an item from the start or end of another (PROC 2.0.0 draft,
//! `RELATED_TIMING` and its table).
//!
//! With `l = offset_min` and `u = offset_max`, the `after_*` and
//! `concurrent_with_*` relations bound the item to `plus(P, l)` and
//! `plus(P, u)` once the related point P has occurred, and keep it waiting
//! until then; the `before_*` relations bound it to `minus(P, u)` and
//! `minus(P, l)` when P is known in advance, and otherwise are only
//! checked when P occurs.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;
use openehr_proc::draft::proc_2_0::definition::related_timing::RelatedTiming;
use openehr_proc::draft::proc_2_0::definition::temporal_relationship::TemporalRelationship;

use crate::temporal::{self, Duration, DurationFault};

/// A relative timing that cannot be computed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RelatedError {
    /// The relationship is outside the `TEMPORAL_RELATIONSHIP` set.
    #[error("{0:?} is not a TEMPORAL_RELATIONSHIP")]
    Relationship(String),
    /// An offset is no duration.
    #[error("an offset is no duration")]
    Offset(#[source] DurationFault),
    /// An offset is negative (`Inv_offset_not_negative`).
    #[error("an offset is negative")]
    Negative,
    /// A bound is out of range.
    #[error("a bound is out of range")]
    Range,
}

/// What is known of the related point P.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    /// P has occurred at this instant.
    Occurred(Timestamp),
    /// P has not occurred and is planned for this instant: the target's
    /// start or end is a timeline, clock or appointment event, or its own
    /// `earliest_start`.
    Planned(Timestamp),
    /// P has not occurred and is not known in advance.
    Unknown,
}

/// Which point of the target a relationship relates to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// The target's start.
    Start,
    /// The target's end.
    End,
}

/// The window a relative timing gives an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// P has yet to occur: the item stays `planned` (the `after_*` and
    /// `concurrent_with_*` relations).
    Waits,
    /// The bounds, each `None` when the relation gives none.
    Bounds {
        /// The `earliest_start`.
        earliest_start: Option<Timestamp>,
        /// The `due_time`.
        due_time: Option<Timestamp>,
    },
    /// A `before_*` relation whose P is not known in advance: no bounds,
    /// and the start is checked when P occurs.
    Checked,
}

/// The relation's direction and its default far bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    After,
    Concurrent,
    Before,
}

fn kind(relationship: &TemporalRelationship) -> Result<(Kind, Anchor), RelatedError> {
    Ok(match relationship {
        TemporalRelationship::AfterStart => (Kind::After, Anchor::Start),
        TemporalRelationship::AfterEnd => (Kind::After, Anchor::End),
        TemporalRelationship::ConcurrentWithStart => (Kind::Concurrent, Anchor::Start),
        TemporalRelationship::ConcurrentWithEnd => (Kind::Concurrent, Anchor::End),
        TemporalRelationship::BeforeStart => (Kind::Before, Anchor::Start),
        TemporalRelationship::BeforeEnd => (Kind::Before, Anchor::End),
        TemporalRelationship::Other(other) => {
            return Err(RelatedError::Relationship(other.clone()));
        }
    })
}

/// The point of the target that `timing` relates to.
///
/// # Errors
///
/// Returns [`RelatedError::Relationship`] for a relationship outside its set.
pub fn anchor(timing: &RelatedTiming) -> Result<Anchor, RelatedError> {
    kind(&timing.relationship).map(|(_, anchor)| anchor)
}

fn offset(value: Option<&Iso8601Duration>) -> Result<Option<Duration>, RelatedError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let read = Duration::read(value).map_err(RelatedError::Offset)?;
    if read.is_negative() && !read.is_zero() {
        return Err(RelatedError::Negative);
    }
    Ok(Some(read))
}

/// `t` moved by `d` in `zone`, forward or back.
fn moved(
    t: Timestamp,
    d: &Duration,
    zone: &TimeZone,
    back: bool,
) -> Result<Timestamp, RelatedError> {
    let zoned = t.to_zoned_datetime(zone.clone());
    let result = if back {
        temporal::minus(&zoned, d)
    } else {
        temporal::plus(&zoned, d)
    };
    result
        .map(|moved| moved.timestamp())
        .map_err(|_range| RelatedError::Range)
}

/// The window `timing` gives an item, P being `point`, in `zone`.
///
/// # Errors
///
/// Returns a [`RelatedError`] for a relationship outside its set, an
/// offset that is no duration or negative, and a bound out of range.
pub fn window(
    timing: &RelatedTiming,
    point: Point,
    zone: &TimeZone,
) -> Result<Window, RelatedError> {
    let (kind, _) = kind(&timing.relationship)?;
    let near = offset(timing.offset_min.as_deref())?.unwrap_or(Duration::ZERO);
    let far = match (offset(timing.offset_max.as_deref())?, kind) {
        (Some(far), _) => Some(far),
        // NOTE: PROC 2.0.0 draft, RELATED_TIMING: an absent `offset_max` is `PT0S` for the
        // `concurrent_with_*` relations and unbounded for the others.
        (None, Kind::Concurrent) => Some(Duration::ZERO),
        (None, _) => None,
    };
    match (kind, point) {
        (Kind::After | Kind::Concurrent, Point::Occurred(p)) => Ok(Window::Bounds {
            earliest_start: Some(moved(p, &near, zone, false)?),
            due_time: far.map(|far| moved(p, &far, zone, false)).transpose()?,
        }),
        (Kind::After | Kind::Concurrent, _) => Ok(Window::Waits),
        (Kind::Before, Point::Occurred(p) | Point::Planned(p)) => Ok(Window::Bounds {
            earliest_start: far.map(|far| moved(p, &far, zone, true)).transpose()?,
            due_time: Some(moved(p, &near, zone, true)?),
        }),
        (Kind::Before, Point::Unknown) => Ok(Window::Checked),
    }
}

/// The windows of several relative timings joined: the item waits while
/// any waits, its `earliest_start` is the latest and its `due_time` the
/// earliest of their bounds, and a checked relation adds none.
#[must_use]
pub fn joined(windows: &[Window]) -> Window {
    let mut earliest_start: Option<Timestamp> = None;
    let mut due_time: Option<Timestamp> = None;
    let mut bounded = false;
    for window in windows {
        match *window {
            Window::Waits => return Window::Waits,
            Window::Bounds {
                earliest_start: start,
                due_time: due,
            } => {
                bounded = true;
                earliest_start = earliest_start.max(start);
                due_time = match (due_time, due) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
            }
            Window::Checked => {}
        }
    }
    if bounded {
        Window::Bounds {
            earliest_start,
            due_time,
        }
    } else {
        Window::Checked
    }
}

/// Whether an item checked against a `before_*` relation missed its window.
///
/// P occurred at `p`, and the item started outside `[minus(P, u),
/// minus(P, l)]` or had not started by `minus(P, l)`, which a
/// `OCCURRENCE_EVENT` of kind `timing_violated` records.
///
/// # Errors
///
/// Returns a [`RelatedError`] for a relationship outside its set, an
/// offset that is no duration or negative, and a bound out of range.
pub fn violated(
    timing: &RelatedTiming,
    p: Timestamp,
    started: Option<Timestamp>,
    zone: &TimeZone,
) -> Result<bool, RelatedError> {
    let Window::Bounds {
        earliest_start,
        due_time,
    } = window(timing, Point::Occurred(p), zone)?
    else {
        return Ok(false);
    };
    let Some(started) = started else {
        return Ok(true);
    };
    Ok(earliest_start.is_some_and(|earliest| started < earliest)
        || due_time.is_some_and(|due| started > due))
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use jiff::tz::TimeZone;
    use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;
    use openehr_proc::draft::proc_2_0::definition::related_timing::RelatedTiming;
    use openehr_proc::draft::proc_2_0::definition::temporal_relationship::TemporalRelationship;

    use super::{Point, RelatedError, Window, joined, violated, window};

    fn timing(relationship: &str, min: Option<&str>, max: Option<&str>) -> RelatedTiming {
        let duration = |value: &str| {
            Box::new(Iso8601Duration {
                value: value.to_owned(),
            })
        };
        RelatedTiming {
            target_id: "culture".to_owned(),
            relationship: TemporalRelationship::from_wire(relationship),
            offset_min: min.map(duration),
            offset_max: max.map(duration),
        }
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn zone() -> TimeZone {
        TimeZone::get("Europe/Amsterdam").unwrap()
    }

    #[test]
    fn after_end_bounds_the_item_from_the_targets_end() {
        let got = window(
            &timing("after_end", Some("PT30M"), Some("PT60M")),
            Point::Occurred(at("2027-01-04T12:00:00Z")),
            &zone(),
        )
        .unwrap();
        assert_eq!(
            Window::Bounds {
                earliest_start: Some(at("2027-01-04T12:30:00Z")),
                due_time: Some(at("2027-01-04T13:00:00Z")),
            },
            got
        );
    }

    #[test]
    fn a_calendar_day_after_the_spring_change_is_23_hours() {
        let got = window(
            &timing("after_start", Some("P1D"), None),
            Point::Occurred(at("2027-03-27T12:00:00Z")),
            &zone(),
        )
        .unwrap();
        assert_eq!(
            Window::Bounds {
                earliest_start: Some(at("2027-03-28T11:00:00Z")),
                due_time: None,
            },
            got
        );
    }

    #[test]
    fn an_after_relation_waits_for_its_point_even_when_planned() {
        let relation = timing("after_start", None, None);
        assert_eq!(
            Window::Waits,
            window(&relation, Point::Unknown, &zone()).unwrap()
        );
        assert_eq!(
            Window::Waits,
            window(
                &relation,
                Point::Planned(at("2027-01-04T12:00:00Z")),
                &zone()
            )
            .unwrap()
        );
    }

    #[test]
    fn concurrent_with_start_defaults_its_far_bound_to_the_point() {
        let got = window(
            &timing("concurrent_with_start", None, None),
            Point::Occurred(at("2027-01-04T12:00:00Z")),
            &zone(),
        )
        .unwrap();
        assert_eq!(
            Window::Bounds {
                earliest_start: Some(at("2027-01-04T12:00:00Z")),
                due_time: Some(at("2027-01-04T12:00:00Z")),
            },
            got
        );
    }

    #[test]
    fn before_start_bounds_from_a_planned_point_or_is_checked() {
        let relation = timing("before_start", Some("PT1H"), Some("PT2H"));
        assert_eq!(
            Window::Bounds {
                earliest_start: Some(at("2027-01-04T10:00:00Z")),
                due_time: Some(at("2027-01-04T11:00:00Z")),
            },
            window(
                &relation,
                Point::Planned(at("2027-01-04T12:00:00Z")),
                &zone()
            )
            .unwrap()
        );
        assert_eq!(
            Window::Checked,
            window(&relation, Point::Unknown, &zone()).unwrap()
        );
        let unbounded = timing("before_end", Some("PT1H"), None);
        assert_eq!(
            Window::Bounds {
                earliest_start: None,
                due_time: Some(at("2027-01-04T11:00:00Z")),
            },
            window(
                &unbounded,
                Point::Planned(at("2027-01-04T12:00:00Z")),
                &zone()
            )
            .unwrap()
        );
    }

    #[test]
    fn a_checked_relation_is_violated_by_a_start_outside_its_window() {
        let relation = timing("before_start", Some("PT1H"), Some("PT2H"));
        let p = at("2027-01-04T12:00:00Z");
        assert!(!violated(&relation, p, Some(at("2027-01-04T10:30:00Z")), &zone()).unwrap());
        assert!(violated(&relation, p, Some(at("2027-01-04T11:30:00Z")), &zone()).unwrap());
        assert!(violated(&relation, p, None, &zone()).unwrap());
    }

    #[test]
    fn joined_windows_take_the_latest_start_and_the_earliest_due() {
        let a = Window::Bounds {
            earliest_start: Some(at("2027-01-04T12:00:00Z")),
            due_time: Some(at("2027-01-04T14:00:00Z")),
        };
        let b = Window::Bounds {
            earliest_start: Some(at("2027-01-04T13:00:00Z")),
            due_time: None,
        };
        assert_eq!(
            Window::Bounds {
                earliest_start: Some(at("2027-01-04T13:00:00Z")),
                due_time: Some(at("2027-01-04T14:00:00Z")),
            },
            joined(&[a, b, Window::Checked])
        );
        assert_eq!(Window::Waits, joined(&[a, Window::Waits]));
    }

    #[test]
    fn an_unknown_relationship_and_a_negative_offset_are_refused() {
        assert!(matches!(
            window(&timing("before", None, None), Point::Unknown, &zone()),
            Err(RelatedError::Relationship(_))
        ));
        assert_eq!(
            Err(RelatedError::Negative),
            window(
                &timing("after_end", Some("-PT1M"), None),
                Point::Unknown,
                &zone()
            )
        );
    }
}
