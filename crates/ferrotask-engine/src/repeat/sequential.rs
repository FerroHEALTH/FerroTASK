// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The iterations of a sequential repeat, one at a time (PROC 2.0.0 draft,
//! `REPEAT_SPEC`, "Iterations").
//!
//! [`next`] runs when iteration n ends. Unless a bound ends the repeat, it
//! creates iteration n+1 with the next `execution_number` and `iteration`,
//! its start gated as a start event would gate it: with `period`, at the
//! later of `plus(start of n, period)` and the end of n; with `schedule`,
//! at the first schedule instant at or after the end of n; with neither,
//! at the end of n. The gate is the new iteration's `earliest_start`, with
//! the [`Slot::EarliestStart`] timer that wakes it. Every slot iteration n
//! overran is recorded as a `STRUCTURE_EVENT` of kind `slot_skipped`, so no
//! slot is made up. [`first`] gates iteration 1 of a scheduled repeat at
//! its first schedule instant.

use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::plan_event::PlanEvent;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::timer_event::TimerEvent;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;

use crate::arm::schedule::{Schedule, ScheduleFault};
use crate::arm::{self, Appointments, ArmError, Slot, Timeline, Timer, instant_set};
use crate::execution::Act;
use crate::history::{self, Attribution, EventRefusal, Header, Pending};
use crate::phase::{Place, Reached, reach_instance, repeat_of};
use crate::temporal::{self, Duration, DurationFault};

/// A next iteration that cannot be computed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SequentialError {
    /// The item is no sequential repeat.
    #[error("{0} is no sequential repeat")]
    NotSequential(String),
    /// The period is no duration.
    #[error("the period is no duration")]
    Period(#[source] DurationFault),
    /// The schedule cannot be read.
    #[error("the schedule cannot be read")]
    Schedule(#[source] ScheduleFault),
    /// The `until` event's instant cannot be computed.
    #[error("the until event's instant cannot be computed")]
    Until(#[source] ArmError),
    /// The iteration number overflows.
    #[error("the iteration number overflows")]
    Count,
    /// An instant is out of range.
    #[error("an instant is out of range")]
    Range,
    /// An event the history model refuses.
    #[error(transparent)]
    Event(#[from] EventRefusal),
}

/// The iteration that ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Iteration {
    /// Its `iteration`, which is also its `execution_number`.
    pub number: i32,
    /// When it started, or when it was created if it never started.
    pub start: Timestamp,
    /// When it ended.
    pub end: Timestamp,
}

/// What ends a repeat before a further iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    /// `max_count` iterations ran.
    MaxCount,
    /// The `until` event occurred, or occurs before the next iteration
    /// could start.
    Until,
    /// `until_condition` is `True`.
    Condition,
}

/// The repeat's own events and conditions as the caller knows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    /// Whether an `until` event that is no timer event has occurred.
    pub until_occurred: bool,
    /// The `until_condition` as evaluated now.
    pub until_condition: UntilCondition,
}

/// A repeat's `until_condition` as evaluated before a further iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UntilCondition {
    /// The repeat has none.
    NotSet,
    /// It is `True`.
    True,
    /// It is `False`, or its result is absent-driven.
    NotTrue,
    /// Its result is unknown.
    Unknown,
}

/// A further iteration and what records it.
#[derive(Debug, Clone, PartialEq)]
pub struct NextIteration {
    /// The new iteration's execution, `planned`, with its creation event.
    pub reached: Reached,
    /// The `slot_skipped` events, then `iteration_created` and
    /// `earliest_start_set`.
    pub events: Vec<Pending>,
    /// The new iteration's record uid and the timer that wakes it at its
    /// gate.
    pub wake: (HierObjectId, Timer),
}

/// What follows an iteration's end.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// A bound ends the repeat.
    Ends(Bound),
    /// `until_condition` is unknown: the iteration waits until it is known
    /// or the item's timeout fires.
    Deferred,
    /// The next iteration.
    Iteration(Box<NextIteration>),
}

/// One iteration's end, as [`next`] reads it.
#[derive(Debug, Clone, Copy)]
pub struct Ended<'a> {
    /// The repeated item.
    pub item: &'a PlanItem,
    /// The task definitions the definition's tasks refine by
    /// `definition_ref`.
    pub task_definitions: &'a [TaskDefinition],
    /// Where it sits.
    pub place: Place<'a>,
    /// The iteration that ended.
    pub last: Iteration,
    /// When the repeated item was reached, which a `DURATION_EVENT` until
    /// counts from.
    pub reached: Timestamp,
    /// The repeat's own events and conditions.
    pub bounds: Bounds,
    /// The execution's timeline.
    pub timeline: &'a Timeline,
    /// The scheduling system's appointments, for an `APPOINTMENT_EVENT`
    /// until.
    pub appointments: &'a dyn Appointments,
    /// The act the new iteration is created by.
    pub act: &'a Act<'a>,
    /// When the iteration ended.
    pub now: &'a ZonedDateTime,
}

fn sequential<'a>(item: &'a PlanItem, id: &str) -> Result<&'a RepeatSpec, SequentialError> {
    repeat_of(item)
        .filter(|repeat| !repeat.parallel)
        .ok_or_else(|| SequentialError::NotSequential(id.to_owned()))
}

/// The instant the next iteration's start is gated at, and the slots the
/// last one overran.
fn gate(
    repeat: &RepeatSpec,
    last: Iteration,
    timeline: &Timeline,
) -> Result<(Timestamp, Vec<Timestamp>), SequentialError> {
    if let Some(period) = &repeat.period {
        let period = Duration::read(period).map_err(SequentialError::Period)?;
        let start = last.start.to_zoned_datetime(timeline.zone().clone());
        let mut skipped = Vec::new();
        let mut k: i32 = 1;
        loop {
            let step = period.times(k).ok_or(SequentialError::Range)?;
            let slot = temporal::plus(&start, &step)
                .map_err(|_range| SequentialError::Range)?
                .timestamp();
            if slot >= last.end {
                // NOTE: PROC 2.0.0 draft, REPEAT_SPEC, Iterations: at the later of
                // plus(start of n, period) and the end of n, so an overrun delays the next one.
                let gate = if k == 1 { slot } else { last.end };
                return Ok((gate, skipped));
            }
            skipped.push(slot);
            k = k.checked_add(1).ok_or(SequentialError::Range)?;
        }
    }
    if let Some(schedule) = &repeat.schedule {
        let schedule =
            Schedule::read(schedule, timeline.zone()).map_err(SequentialError::Schedule)?;
        let skipped = schedule
            .between(last.start, last.end)
            .map_err(SequentialError::Schedule)?
            .into_iter()
            .filter(|slot| *slot > last.start)
            .collect();
        let gate = schedule
            .at_or_after(last.end)
            .map_err(SequentialError::Schedule)?;
        return Ok((gate, skipped));
    }
    Ok((last.end, Vec::new()))
}

/// The instant a timer `until` occurs at, if it is a timer event.
fn until_instant(
    until: &PlanEvent,
    reached: Timestamp,
    timeline: &Timeline,
    appointments: &dyn Appointments,
) -> Result<Option<Timestamp>, SequentialError> {
    let event = match until {
        PlanEvent::DurationEvent(event) => TimerEvent::DurationEvent(event.clone()),
        PlanEvent::TimelineEvent(event) => TimerEvent::TimelineEvent(event.clone()),
        PlanEvent::ClockEvent(event) => TimerEvent::ClockEvent(event.clone()),
        PlanEvent::AppointmentEvent(event) => TimerEvent::AppointmentEvent(event.clone()),
        PlanEvent::ItemEvent(_) | PlanEvent::NotificationEvent(_) | PlanEvent::StateTrigger(_) => {
            return Ok(None);
        }
    };
    arm::occurs(&event, reached, timeline, appointments).map_err(SequentialError::Until)
}

/// What follows the end of iteration `ended.last` of a sequential repeat.
///
/// `uid` mints the new iteration's `uid`.
///
/// # Errors
///
/// Returns a [`SequentialError`] for an item that is no sequential
/// repeat, a period or schedule that does not read, an `until` whose
/// instant cannot be computed, and an event the history refuses.
pub fn next(
    ended: &Ended<'_>,
    uid: &mut dyn FnMut() -> HierObjectId,
) -> Result<Next, SequentialError> {
    let id = crate::group::discretionary::item_id(ended.item);
    let repeat = sequential(ended.item, id)?;
    if repeat.max_count.is_some_and(|max| ended.last.number >= max) {
        return Ok(Next::Ends(Bound::MaxCount));
    }
    match ended.bounds.until_condition {
        UntilCondition::True => return Ok(Next::Ends(Bound::Condition)),
        UntilCondition::Unknown => return Ok(Next::Deferred),
        UntilCondition::NotTrue | UntilCondition::NotSet => {}
    }
    if ended.bounds.until_occurred {
        return Ok(Next::Ends(Bound::Until));
    }
    let (gate, skipped) = gate(repeat, ended.last, ended.timeline)?;
    if let Some(until) = &repeat.until
        && let Some(at) = until_instant(until, ended.reached, ended.timeline, ended.appointments)?
        && at <= gate
    {
        return Ok(Next::Ends(Bound::Until));
    }
    let number = ended
        .last
        .number
        .checked_add(1)
        .ok_or(SequentialError::Count)?;
    let mut reached = reach_instance(
        ended.item,
        ended.task_definitions,
        ended.place,
        number,
        ended.act,
        uid,
    );
    let text = ended.timeline.text(gate);
    let mut record = None;
    for task in &mut reached.tasks {
        task.earliest_start = Some(Box::new(text.clone()));
        record.get_or_insert_with(|| (task.uid.clone(), task.item_id.clone()));
    }
    for group in &mut reached.groups {
        if group.item_id == id {
            group.earliest_start = Some(Box::new(text.clone()));
            record.get_or_insert_with(|| (group.uid.clone(), group.item_id.clone()));
        }
    }
    for event in &mut reached.events {
        if let ExecutionEvent::TaskTransitionEvent(transition) = event
            && let TaskTransitionEvent::ItemExecutionCreatedEvent(created) = transition.as_mut()
            && created.item_id == id
        {
            created.earliest_start = Some(Box::new(text.clone()));
        }
    }
    let (record, item_id) = record.ok_or(SequentialError::Count)?;
    let header = || Header::new(ended.now, Attribution::system());
    let mut events = Vec::new();
    for slot in skipped {
        events.push(instant_set(
            StructureEventKind::SlotSkipped,
            &record,
            &item_id,
            ended.timeline.text(slot),
            ended.now,
        )?);
    }
    events.push(history::shape(
        header(),
        StructureEventKind::IterationCreated,
        Some(record.clone()),
        Some(item_id.clone()),
        None,
    )?);
    events.push(instant_set(
        StructureEventKind::EarliestStartSet,
        &record,
        &item_id,
        text,
        ended.now,
    )?);
    Ok(Next::Iteration(Box::new(NextIteration {
        reached,
        events,
        wake: (
            record,
            Timer {
                slot: Slot::EarliestStart,
                due: gate,
            },
        ),
    })))
}

/// The instant iteration 1 of a scheduled sequential repeat reached at
/// `reached` is gated at: the first schedule instant at or after it.
///
/// `None` for a repeat with no schedule, whose first iteration is not
/// gated.
///
/// # Errors
///
/// Returns [`SequentialError::Schedule`] for a schedule that does not read.
pub fn first(
    repeat: &RepeatSpec,
    reached: Timestamp,
    timeline: &Timeline,
) -> Result<Option<Timestamp>, SequentialError> {
    let Some(schedule) = &repeat.schedule else {
        return Ok(None);
    };
    if repeat.parallel {
        return Ok(None);
    }
    Schedule::read(schedule, timeline.zone())
        .and_then(|schedule| schedule.at_or_after(reached))
        .map(Some)
        .map_err(SequentialError::Schedule)
}
