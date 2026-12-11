// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The relative timing of a waiting task read again after a move of the
//! items it relates to (PROC 2.0.0 draft, `RELATED_TIMING`).
//!
//! [`retime`] joins the windows of a `planned` task's `start.related`
//! against the current start and end of each target, writes the
//! `earliest_start` and `due_time` they give with their
//! `earliest_start_set` and `due_time_set` events, asks for the
//! [`Slot::EarliestStart`] timer that wakes the task at its
//! `earliest_start`, and records a `timing_violated` event for a
//! `before_*` relation that was only checked once its point occurs outside
//! the window. A `before_*` relation is bounded only by the target's
//! planned instant, so a point that becomes known only by occurring is
//! checked, never bounded after the fact.

use std::collections::BTreeSet;

use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::related_timing::RelatedTiming;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::temporal_relationship::TemporalRelationship;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;

use super::related::{self, Anchor, Point, Window};
use super::{ArmError, Slot, Specs, Timeline, Timer, instant, instant_set};
use crate::history::{self, Attribution, Header, Pending};

/// What is known of the latest execution of a related item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Target {
    /// When it started.
    pub started: Option<Timestamp>,
    /// When it ended.
    pub ended: Option<Timestamp>,
    /// The instant its start is planned for, from its timer events or its
    /// `earliest_start` ([`planned_start`]).
    pub planned_start: Option<Timestamp>,
}

impl Target {
    /// What is known of the item execution with these times, its start
    /// planned for `planned_start`.
    ///
    /// # Errors
    ///
    /// Returns [`ArmError::Instant`] for a time that is no instant.
    pub fn of(task: &TaskExecution, planned_start: Option<Timestamp>) -> Result<Self, ArmError> {
        Ok(Self {
            started: task.start_time.as_deref().map(instant).transpose()?,
            ended: task.end_time.as_deref().map(instant).transpose()?,
            planned_start,
        })
    }
}

/// The instant an item's start is planned for.
///
/// When every event of its `start` is a timer event armed at a known
/// instant and it has no preconditions, it is the latest of those instants
/// and its `earliest_start`; otherwise its `earliest_start` alone.
#[must_use]
pub fn planned_start(
    specs: &Specs<'_>,
    timers: &[Timer],
    earliest_start: Option<Timestamp>,
) -> Option<Timestamp> {
    let Some(start) = specs.start else {
        return earliest_start;
    };
    if start.preconditions.is_some() {
        return earliest_start;
    }
    let events = start.events.as_ref().map_or(0, Vec::len);
    let mut latest = earliest_start;
    for index in 0..events {
        let due = timers
            .iter()
            .find(|timer| timer.slot == Slot::Start(index))
            .map(|timer| timer.due)?;
        latest = latest.max(Some(due));
    }
    latest
}

/// A waiting task's relative timing as it reads now.
#[derive(Debug, Clone, PartialEq)]
pub struct Retimed {
    /// The task with its `earliest_start` and `due_time`.
    pub task: TaskExecution,
    /// The `earliest_start_set`, `due_time_set` and `timing_violated`
    /// events.
    pub events: Vec<Pending>,
    /// The joined window, which the task's gate reads.
    pub window: Window,
    /// The timer to arm at an `earliest_start` still to come.
    pub wake: Option<Timer>,
}

/// One waiting task to retime.
#[derive(Debug, Clone, Copy)]
pub struct Waiting<'a> {
    /// The `planned` task.
    pub task: &'a TaskExecution,
    /// Its `start`.
    pub start: &'a StartSpec,
    /// The instant its timeout gives, which bounds its `due_time` too.
    pub timeout_due: Option<Timestamp>,
}

/// The point P of `timing` as it is known, and whether it has occurred.
fn point_of(
    timing: &RelatedTiming,
    known: Target,
) -> Result<(Point, Option<Timestamp>, bool), ArmError> {
    let anchor = related::anchor(timing).map_err(ArmError::Related)?;
    let (occurred, planned) = match anchor {
        Anchor::Start => (known.started, known.planned_start),
        Anchor::End => (known.ended, None),
    };
    let before = matches!(
        timing.relationship,
        TemporalRelationship::BeforeStart | TemporalRelationship::BeforeEnd
    );
    let point = match (before, occurred, planned) {
        (true, _, Some(planned)) => Point::Planned(planned),
        (true, _, None) | (false, None, _) => Point::Unknown,
        (false, Some(occurred), _) => Point::Occurred(occurred),
    };
    Ok((point, occurred, before))
}

/// The `timing_violated` events of the open task `waiting`.
///
/// Each `before_*` relation with no planned point whose point has occurred
/// is checked once, and is violated when the task did not start inside its
/// window.
///
/// `target` and `checked` are as for [`retime`].
///
/// # Errors
///
/// Returns an [`ArmError`] for a relation whose window does not compute,
/// a record time that is no instant and an event the history refuses.
pub fn check(
    waiting: Waiting<'_>,
    target: &dyn Fn(&str) -> Option<Target>,
    checked: &mut BTreeSet<usize>,
    timeline: &Timeline,
    now: &ZonedDateTime,
) -> Result<Vec<Pending>, ArmError> {
    let task = waiting.task;
    let mut events = Vec::new();
    for (index, timing) in waiting.start.related.iter().flatten().enumerate() {
        let (point, occurred, before) =
            point_of(timing, target(&timing.target_id).unwrap_or_default())?;
        let (true, Point::Unknown, Some(p)) = (before, point, occurred) else {
            continue;
        };
        if !checked.insert(index) {
            continue;
        }
        let started = task.start_time.as_deref().map(instant).transpose()?;
        if related::violated(timing, p, started, timeline.zone()).map_err(ArmError::Related)? {
            events.push(history::shape(
                Header::new(now, Attribution::system()),
                StructureEventKind::TimingViolated,
                Some(task.uid.clone()),
                Some(task.item_id.clone()),
                None,
            )?);
        }
    }
    Ok(events)
}

/// Reads the relative timing of the `planned` task `waiting` again at
/// `now`, with the checks of [`check`].
///
/// `target` gives what is known of the latest execution of an item of the
/// same task plan execution by its id, and `checked` holds the indexes of
/// the `before_*` relations whose point was checked already, to which a
/// relation checked now is added.
///
/// # Errors
///
/// Returns an [`ArmError`] for a relation whose window does not compute,
/// a record time that is no instant and an event the history refuses.
pub fn retime(
    waiting: Waiting<'_>,
    target: &dyn Fn(&str) -> Option<Target>,
    checked: &mut BTreeSet<usize>,
    timeline: &Timeline,
    now: &ZonedDateTime,
) -> Result<Retimed, ArmError> {
    let task = waiting.task;
    let mut events = check(waiting, target, checked, timeline, now)?;
    let mut windows = Vec::new();
    for timing in waiting.start.related.iter().flatten() {
        let (point, _, _) = point_of(timing, target(&timing.target_id).unwrap_or_default())?;
        windows.push(related::window(timing, point, timeline.zone()).map_err(ArmError::Related)?);
    }
    let window = related::joined(&windows);
    let (earliest, related_due) = match window {
        Window::Bounds {
            earliest_start,
            due_time,
        } => (earliest_start, due_time),
        Window::Waits | Window::Checked => (None, None),
    };
    let due = match (related_due, waiting.timeout_due) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let mut retimed = task.clone();
    let current = |value: Option<&Iso8601DateTime>| value.map(instant).transpose();
    if let Some(earliest) = earliest
        && current(task.earliest_start.as_deref())? != Some(earliest)
    {
        let text = timeline.text(earliest);
        retimed.earliest_start = Some(Box::new(text.clone()));
        events.push(instant_set(
            StructureEventKind::EarliestStartSet,
            &task.uid,
            &task.item_id,
            text,
            now,
        )?);
    }
    if let Some(due) = due
        && current(task.due_time.as_deref())? != Some(due)
    {
        let text = timeline.text(due);
        retimed.due_time = Some(Box::new(text.clone()));
        events.push(instant_set(
            StructureEventKind::DueTimeSet,
            &task.uid,
            &task.item_id,
            text,
            now,
        )?);
    }
    let wake = earliest
        .filter(|earliest| *earliest > now.timestamp())
        .map(|due| Timer {
            slot: Slot::EarliestStart,
            due,
        });
    Ok(Retimed {
        task: retimed,
        events,
        window,
        wake,
    })
}
