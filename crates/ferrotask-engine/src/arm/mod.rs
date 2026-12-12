// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The timers a reached item arms, and what each does when it fires (PROC
//! 2.0.0 draft, "Timing and events").
//!
//! An item arms its timers when it is reached and they are disarmed when
//! it ends ("Arming"), so [`arm`] runs over the records a reach creates:
//! one timer per timer event of its `start` and its `exit`, and one for
//! its `timeout`, each due at the instant its event gives in the
//! execution's [`Timeline`]. A timeout also sets the item's `due_time`.
//! [`stamp`] writes that `due_time` into each record a reach created and
//! its creation event, and [`related`] gives the `earliest_start` and
//! `due_time` of a `RELATED_TIMING`, with the [`Slot::EarliestStart`]
//! timer that wakes the item once that instant passes. [`rederive`]
//! derives the timers of an execution's live records again after a
//! restore. When a timer
//! fires, [`fired`] is its `timer_fired` event, a start timer counts as
//! its event having occurred, [`Gate`] decides whether the waiting task
//! becomes available and [`enable`] makes it so, an exit timer triggers
//! the exit of [`crate::exit`], and [`timeout`] applies a timeout's
//! outcome. Every instant is computed by the CDS draft's `plus` in the
//! execution's zone and compared on the UTC time line. The module is
//! pure; the store keeps the timers.

pub mod events;
pub mod related;
pub mod retime;
pub mod schedule;
pub mod timeout;

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::appointment_event::AppointmentEvent;
use openehr_proc::draft::proc_2_0::definition::choice_branch::ChoiceBranch;
use openehr_proc::draft::proc_2_0::definition::choice_kind::ChoiceKind;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::definition::plan_event::PlanEvent;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::definition::task_plan::TaskPlan;
use openehr_proc::draft::proc_2_0::definition::timeout_spec::TimeoutSpec;
use openehr_proc::draft::proc_2_0::definition::timer_event::TimerEvent;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution as ItemRecord;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::structure_event::StructureEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent;

use crate::history::{self, Attribution, EventRefusal, Header, ItemExecution, Move, Pending};
use crate::lifecycle::{Cause, EngineMove, Item, Task};
use crate::phase::Reached;
use crate::temporal::{self, Duration, DurationFault};
use related::Window;
use schedule::{Schedule, ScheduleFault};

/// A timer that cannot be armed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ArmError {
    /// The execution's zone is no IANA zone.
    #[error("the execution's time zone {0:?} is no IANA zone")]
    Zone(String),
    /// The execution has no timeline origin: it is not active.
    #[error("the execution has no timeline origin")]
    NoOrigin,
    /// An instant of a record is no RFC 3339 instant.
    #[error("{0:?} is no instant")]
    Instant(String),
    /// A duration of the definition is no duration.
    #[error("a duration is no duration")]
    Duration(#[source] DurationFault),
    /// A time of day is no civil time.
    #[error("{0:?} is no time of day")]
    TimeOfDay(String),
    /// A schedule cannot be read.
    #[error("a schedule cannot be read")]
    Schedule(#[source] ScheduleFault),
    /// A timeout names neither or both of `after` and `at`
    /// (`Inv_one_bound`).
    #[error("a timeout names exactly one of after and at")]
    Bound,
    /// A relative timing cannot be computed.
    #[error("a relative timing cannot be computed")]
    Related(#[source] related::RelatedError),
    /// An event the history model refuses.
    #[error(transparent)]
    Event(#[from] EventRefusal),
    /// An instant is out of range.
    #[error("an instant is out of range")]
    Range,
}

/// An execution's timeline: its zone and its `timeline_origin`.
#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    zone: TimeZone,
    origin: Timestamp,
}

impl Timeline {
    /// The timeline of `zone` with origin `origin`.
    #[must_use]
    pub const fn new(zone: TimeZone, origin: Timestamp) -> Self {
        Self { zone, origin }
    }

    /// The timeline of an activated execution.
    ///
    /// # Errors
    ///
    /// Returns [`ArmError::Zone`] for a zone that is no IANA zone,
    /// [`ArmError::NoOrigin`] before activation and [`ArmError::Instant`]
    /// for an origin that is no instant.
    pub fn of(execution: &WorkPlanExecution) -> Result<Self, ArmError> {
        let zone = TimeZone::get(&execution.time_zone)
            .map_err(|_unknown| ArmError::Zone(execution.time_zone.clone()))?;
        let origin = execution
            .timeline_origin
            .as_deref()
            .ok_or(ArmError::NoOrigin)?;
        Ok(Self {
            zone,
            origin: instant(origin)?,
        })
    }

    /// The execution's zone.
    #[must_use]
    pub const fn zone(&self) -> &TimeZone {
        &self.zone
    }

    /// The timeline origin.
    #[must_use]
    pub const fn origin(&self) -> Timestamp {
        self.origin
    }

    fn plus(&self, t: Timestamp, d: &Duration) -> Result<Timestamp, ArmError> {
        temporal::plus(&t.to_zoned_datetime(self.zone.clone()), d)
            .map(|moved| moved.timestamp())
            .map_err(|_range| ArmError::Range)
    }

    /// `t` as the history records an instant, in the execution's zone.
    #[must_use]
    pub fn text(&self, t: Timestamp) -> Iso8601DateTime {
        Header::new(
            &t.to_zoned_datetime(self.zone.clone()),
            Attribution::system(),
        )
        .time()
        .clone()
    }
}

/// Reads a record's instant.
///
/// # Errors
///
/// Returns [`ArmError::Instant`] for a value that is no RFC 3339 instant.
pub fn instant(value: &Iso8601DateTime) -> Result<Timestamp, ArmError> {
    value
        .value
        .parse()
        .map_err(|_bad| ArmError::Instant(value.value.clone()))
}

/// What a timer stands for in its item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Slot {
    /// The timer event at this index of `start.events`.
    Start(usize),
    /// The timer event at this index of `exit.events`.
    Exit(usize),
    /// The `timeout`.
    Timeout,
    /// The `earliest_start` a relative timing gives, at which the gate is
    /// read again.
    EarliestStart,
    /// The timeout of a sequential repeat's ended iteration, which ends the
    /// repeat while its `until_condition` defers the next iteration.
    Deferral,
    /// The event of the branch at this index of an event choice group's
    /// `branches`, armed in that branch's scope.
    Branch(usize),
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(index) => write!(f, "start/{index}"),
            Self::Exit(index) => write!(f, "exit/{index}"),
            Self::Timeout => f.write_str("timeout"),
            Self::EarliestStart => f.write_str("earliest_start"),
            Self::Deferral => f.write_str("deferral"),
            Self::Branch(index) => write!(f, "branch/{index}"),
        }
    }
}

/// A timer kind that names no [`Slot`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} names no timer of an item")]
pub struct UnknownSlot(pub String);

impl FromStr for Slot {
    type Err = UnknownSlot;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let unknown = || UnknownSlot(text.to_owned());
        let index = |rest: &str| rest.parse::<usize>().map_err(|_bad| unknown());
        match text {
            "timeout" => Ok(Self::Timeout),
            "earliest_start" => Ok(Self::EarliestStart),
            "deferral" => Ok(Self::Deferral),
            _ => match text.split_once('/') {
                Some(("start", rest)) => index(rest).map(Self::Start),
                Some(("exit", rest)) => index(rest).map(Self::Exit),
                Some(("branch", rest)) => index(rest).map(Self::Branch),
                _ => Err(unknown()),
            },
        }
    }
}

/// One timer to arm in an item's scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timer {
    /// What it stands for.
    pub slot: Slot,
    /// When it is due.
    pub due: Timestamp,
}

impl Timer {
    /// The key that arms this timer of the record `record` once.
    #[must_use]
    pub fn key(&self, record: &HierObjectId) -> String {
        format!("{}/{}", record.value(), self.slot)
    }
}

/// The point an appointment holds, which the scheduling system that holds
/// the appointment gives (`APPOINTMENT_EVENT`).
pub trait Appointments: fmt::Debug {
    /// The instant of `event`'s `point` of its appointment, or `None` while
    /// the scheduling system gives none.
    fn point(&self, event: &AppointmentEvent) -> Option<Timestamp>;
}

/// No scheduling system: no appointment has a point.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoAppointments;

impl Appointments for NoAppointments {
    fn point(&self, _event: &AppointmentEvent) -> Option<Timestamp> {
        None
    }
}

/// The timing members of an item or a task plan.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Specs<'a> {
    /// The `start`.
    pub start: Option<&'a StartSpec>,
    /// The `exit`.
    pub exit: Option<&'a ExitSpec>,
    /// The `timeout`.
    pub timeout: Option<&'a TimeoutSpec>,
    /// The branches of an event choice group, each of whose `event`s it
    /// waits for until one occurs (`CHOICE_GROUP`, `choice_kind` `event`).
    pub branches: Option<&'a [ChoiceBranch]>,
}

impl<'a> Specs<'a> {
    /// The timing members of `item`.
    #[must_use]
    pub fn of(item: &'a PlanItem) -> Self {
        macro_rules! specs {
            ($item:expr) => {
                Self {
                    start: $item.start.as_deref(),
                    exit: $item.exit.as_deref(),
                    timeout: $item.timeout.as_deref(),
                    branches: None,
                }
            };
        }
        match item {
            PlanItem::ChoiceGroup(item) => Self {
                branches: (item.choice_kind == ChoiceKind::Event).then_some(&*item.branches),
                ..specs!(item)
            },
            PlanItem::DecisionTask(item) => specs!(item),
            PlanItem::ExternalRequestTask(item) => specs!(item),
            PlanItem::HandOffTask(item) => specs!(item),
            PlanItem::PerformableTask(item) => specs!(item),
            PlanItem::SubPlanTask(item) => specs!(item),
            PlanItem::SystemRequestTask(item) => specs!(item),
            PlanItem::TaskGroup(item) => Self::of_group(item),
        }
    }

    /// The timing members of the task group `group`.
    #[must_use]
    pub fn of_group(group: &'a TaskGroup) -> Self {
        Self {
            start: group.start.as_deref(),
            exit: group.exit.as_deref(),
            timeout: group.timeout.as_deref(),
            branches: None,
        }
    }

    /// The timing members of the task plan `plan`.
    #[must_use]
    pub fn of_plan(plan: &'a TaskPlan) -> Self {
        Self {
            start: plan.start.as_deref(),
            exit: plan.exit.as_deref(),
            timeout: plan.timeout.as_deref(),
            branches: None,
        }
    }

    /// The timing members of the item `item_id` of the task plan `plan_id`
    /// of `definition`.
    #[must_use]
    pub fn find(definition: &'a WorkPlan, plan_id: &str, item_id: &str) -> Option<Self> {
        let plan = definition.plans.iter().find(|plan| plan.id == plan_id)?;
        in_group(&plan.body, item_id)
    }
}

/// The timing members of `item_id` within `group`, the group included.
fn in_group<'a>(group: &'a TaskGroup, item_id: &str) -> Option<Specs<'a>> {
    if group.id == item_id {
        return Some(Specs::of_group(group));
    }
    let discretionary = group
        .discretionary_items
        .iter()
        .flatten()
        .map(|discretionary| &*discretionary.item);
    group
        .members
        .iter()
        .chain(discretionary)
        .find_map(|member| in_item(member, item_id))
}

fn in_item<'a>(item: &'a PlanItem, item_id: &str) -> Option<Specs<'a>> {
    match item {
        PlanItem::TaskGroup(group) => in_group(group, item_id),
        PlanItem::ChoiceGroup(choice) if choice.id != item_id => choice
            .branches
            .iter()
            .find_map(|branch| in_item(&branch.body, item_id)),
        _ => (crate::group::discretionary::item_id(item) == item_id).then(|| Specs::of(item)),
    }
}

/// The instant `event` occurs at for an item reached at `reached`, or
/// `None` for an appointment the scheduling system gives no point for.
///
/// # Errors
///
/// Returns an [`ArmError`] for a duration, time of day or schedule that
/// does not read, and an instant out of range.
pub fn occurs(
    event: &TimerEvent,
    reached: Timestamp,
    timeline: &Timeline,
    appointments: &dyn Appointments,
) -> Result<Option<Timestamp>, ArmError> {
    let duration = |value| Duration::read(value).map_err(ArmError::Duration);
    match event {
        TimerEvent::DurationEvent(event) => timeline
            .plus(reached, &duration(&event.duration)?)
            .map(Some),
        TimerEvent::TimelineEvent(event) => {
            let moved = timeline.plus(timeline.origin, &duration(&event.offset)?)?;
            let Some(time_of_day) = &event.time_of_day else {
                return Ok(Some(moved));
            };
            let time: jiff::civil::Time = time_of_day
                .value
                .parse()
                .map_err(|_bad| ArmError::TimeOfDay(time_of_day.value.clone()))?;
            let day = moved.to_zoned_datetime(timeline.zone.clone()).date();
            // NOTE: PROC 2.0.0 draft, TIMELINE_EVENT: a civil time the zone skips moves forward
            // by the gap, and one it repeats takes its first occurrence.
            timeline
                .zone
                .to_ambiguous_zoned_datetime(day.to_datetime(time))
                .compatible()
                .map(|zoned| Some(zoned.timestamp()))
                .map_err(|_range| ArmError::Range)
        }
        TimerEvent::ClockEvent(event) => Schedule::read(&event.schedule, &timeline.zone)
            .and_then(|schedule| schedule.next_after(reached))
            .map(Some)
            .map_err(ArmError::Schedule),
        TimerEvent::AppointmentEvent(event) => {
            let Some(point) = appointments.point(event) else {
                return Ok(None);
            };
            match &event.offset {
                Some(offset) => timeline.plus(point, &duration(offset)?).map(Some),
                None => Ok(Some(point)),
            }
        }
    }
}

/// The timer event a plan event is, if it is one.
fn timer_event(event: &PlanEvent) -> Option<TimerEvent> {
    Some(match event {
        PlanEvent::AppointmentEvent(event) => TimerEvent::AppointmentEvent(event.clone()),
        PlanEvent::ClockEvent(event) => TimerEvent::ClockEvent(event.clone()),
        PlanEvent::DurationEvent(event) => TimerEvent::DurationEvent(event.clone()),
        PlanEvent::TimelineEvent(event) => TimerEvent::TimelineEvent(event.clone()),
        PlanEvent::ItemEvent(_) | PlanEvent::NotificationEvent(_) | PlanEvent::StateTrigger(_) => {
            return None;
        }
    })
}

/// The timers an item reached at `reached` arms, with the `due_time` its
/// timeout gives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Armed {
    /// The timers, start events first, then exit events, then the events of
    /// an event choice group's branches, then the timeout.
    pub timers: Vec<Timer>,
    /// The instant the timeout gives, `plus(reached, after)` for `after`.
    pub due_time: Option<Timestamp>,
}

/// The timers of an item with timing members `specs` reached at `reached`
/// ("Arming"; `TIMEOUT_SPEC`).
///
/// For a task plan `reached` is its `start_time`; for any other item, the
/// creation of its execution.
///
/// # Errors
///
/// Returns an [`ArmError`] for a timeout with no single bound and for an
/// instant that cannot be computed.
pub fn arm(
    specs: &Specs<'_>,
    reached: Timestamp,
    timeline: &Timeline,
    appointments: &dyn Appointments,
) -> Result<Armed, ArmError> {
    let mut armed = Armed::default();
    let events = |list: Option<&Vec<PlanEvent>>| list.cloned().unwrap_or_default();
    let start = events(specs.start.and_then(|start| start.events.as_ref()));
    let exit = events(specs.exit.and_then(|exit| exit.events.as_ref()));
    let branches =
        specs
            .branches
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, branch)| {
                branch
                    .event
                    .as_deref()
                    .map(|event| (Slot::Branch(index), event))
            });
    for (slot, event) in start
        .iter()
        .enumerate()
        .map(|(index, event)| (Slot::Start(index), event))
        .chain(
            exit.iter()
                .enumerate()
                .map(|(index, event)| (Slot::Exit(index), event)),
        )
        .chain(branches)
    {
        let Some(event) = timer_event(event) else {
            continue;
        };
        if let Some(due) = occurs(&event, reached, timeline, appointments)? {
            armed.timers.push(Timer { slot, due });
        }
    }
    if let Some(timeout) = specs.timeout {
        let due = match (&timeout.after, &timeout.at) {
            (Some(after), None) => {
                Some(timeline.plus(reached, &Duration::read(after).map_err(ArmError::Duration)?)?)
            }
            (None, Some(at)) => occurs(at, reached, timeline, appointments)?,
            _ => return Err(ArmError::Bound),
        };
        if let Some(due) = due {
            armed.timers.push(Timer {
                slot: Slot::Timeout,
                due,
            });
            armed.due_time = Some(due);
        }
    }
    Ok(armed)
}

/// The timers one reached record arms.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordTimers {
    /// The task plan, group or task execution, whose scope holds them.
    pub record: HierObjectId,
    /// The timers.
    pub timers: Vec<Timer>,
    /// The id of each branch of an event choice group, by index, whose
    /// scope holds its [`Slot::Branch`] timer; empty for any other record.
    pub branches: Vec<String>,
}

/// The ids of the branches `specs` waits for, by index.
fn branch_ids(specs: &Specs<'_>) -> Vec<String> {
    specs
        .branches
        .into_iter()
        .flatten()
        .map(|branch| branch.id.clone())
        .collect()
}

/// The task plan executions a reach is armed against.
#[derive(Debug, Clone, Copy)]
pub struct Plans<'a> {
    /// The execution's task plan executions, in which each reached record's
    /// plan is found.
    pub known: &'a [TaskPlanExecution],
    /// The task plan executions the reach started, whose own timers it arms.
    pub started: &'a [TaskPlanExecution],
}

/// Arms the records a reach created at `at`.
///
/// Each record gets its timers, with the `due_time` a timeout gives written
/// into the record and into its `ITEM_EXECUTION_CREATED_EVENT`, among
/// `events` or the reach's own; each record's plan is found among
/// `plans.known`, and each task plan in `plans.started` that started gets
/// its timers too.
///
/// # Errors
///
/// Returns an [`ArmError`] for a timing member of the definition that
/// does not compute, and [`ArmError::Instant`] for a plan's `start_time`
/// that is no instant.
pub fn stamp(
    reached: &mut Reached,
    events: &mut [ExecutionEvent],
    plans: Plans<'_>,
    definition: &WorkPlan,
    at: Timestamp,
    timeline: &Timeline,
    appointments: &dyn Appointments,
) -> Result<Vec<RecordTimers>, ArmError> {
    let mut armed = plan_timers(plans.started, definition, timeline, appointments)?;
    let plan_id = |plan_execution: &HierObjectId| {
        plans
            .known
            .iter()
            .find(|plan| &plan.uid == plan_execution)
            .map(|plan| plan.plan_id.clone())
    };
    let mut stamped: Vec<(
        HierObjectId,
        Option<Iso8601DateTime>,
        Option<Iso8601DateTime>,
    )> = Vec::new();
    for (uid, plan_execution, item_id, iteration, due_slot, earliest_slot) in reached
        .groups
        .iter_mut()
        .map(|group| {
            (
                group.uid.clone(),
                group.plan_execution.clone(),
                group.item_id.clone(),
                group.iteration,
                &mut group.due_time,
                &mut group.earliest_start,
            )
        })
        .chain(reached.tasks.iter_mut().map(|task| {
            (
                task.uid.clone(),
                task.plan_execution.clone(),
                task.item_id.clone(),
                task.iteration,
                &mut task.due_time,
                &mut task.earliest_start,
            )
        }))
    {
        let Some(specs) = plan_id(&plan_execution)
            .as_deref()
            .and_then(|plan_id| Specs::find(definition, plan_id, &item_id))
        else {
            continue;
        };
        let mut timers = arm(&specs, at, timeline, appointments)?;
        let due = timers.due_time.map(|due| timeline.text(due));
        let gated = first_gate(definition, &item_id, iteration, at, timeline)?;
        let earliest = gated.map(|gate| timeline.text(gate));
        if let Some(gate) = gated {
            timers.timers.push(Timer {
                slot: Slot::EarliestStart,
                due: gate,
            });
        }
        if let Some(due) = &due {
            *due_slot = Some(Box::new(due.clone()));
        }
        if let Some(earliest) = &earliest {
            *earliest_slot = Some(Box::new(earliest.clone()));
        }
        if due.is_some() || earliest.is_some() {
            stamped.push((uid.clone(), earliest, due));
        }
        if !timers.timers.is_empty() {
            armed.push(RecordTimers {
                record: uid,
                timers: timers.timers,
                branches: branch_ids(&specs),
            });
        }
    }
    for event in events.iter_mut().chain(reached.events.iter_mut()) {
        if let ExecutionEvent::TaskTransitionEvent(transition) = event
            && let TaskTransitionEvent::ItemExecutionCreatedEvent(created) = transition.as_mut()
            && let Some((_, earliest, due)) = stamped
                .iter()
                .find(|(uid, _, _)| *uid == created.item_execution)
        {
            created.earliest_start = earliest.clone().map(Box::new);
            created.due_time = due.clone().map(Box::new);
        }
    }
    Ok(armed)
}

/// The timers of each task plan in `plans` that started.
fn plan_timers(
    plans: &[TaskPlanExecution],
    definition: &WorkPlan,
    timeline: &Timeline,
    appointments: &dyn Appointments,
) -> Result<Vec<RecordTimers>, ArmError> {
    let mut armed = Vec::new();
    for plan in plans {
        let (Some(start), Some(spec)) = (
            plan.start_time.as_deref(),
            definition.plans.iter().find(|spec| spec.id == plan.plan_id),
        ) else {
            continue;
        };
        let timers = arm(
            &Specs::of_plan(spec),
            instant(start)?,
            timeline,
            appointments,
        )?;
        if !timers.timers.is_empty() {
            armed.push(RecordTimers {
                record: plan.uid.clone(),
                timers: timers.timers,
                branches: Vec::new(),
            });
        }
    }
    Ok(armed)
}

/// The gate of the first iteration of the scheduled sequential repeat
/// `item_id` reached at `at`, if it is one.
fn first_gate(
    definition: &WorkPlan,
    item_id: &str,
    iteration: Option<i32>,
    at: Timestamp,
    timeline: &Timeline,
) -> Result<Option<Timestamp>, ArmError> {
    let (Some(1), Some(item)) = (iteration, crate::phase::plan_item(definition, item_id)) else {
        return Ok(None);
    };
    let Some(repeat) = crate::phase::repeat_of(item) else {
        return Ok(None);
    };
    // NOTE: PROC 2.0.0 draft, REPEAT_SPEC: a schedule gives the iterations' start times, so the
    // first iteration starts at the first schedule instant too.
    crate::repeat::sequential::first(repeat, at, timeline).map_err(|error| match error {
        crate::repeat::sequential::SequentialError::Schedule(fault) => ArmError::Schedule(fault),
        _ => ArmError::Range,
    })
}

/// The plan id of the task plan execution `plan_execution` among `plans`.
fn plan_of(plans: &[TaskPlanExecution], plan_execution: &HierObjectId) -> Option<String> {
    plans
        .iter()
        .find(|plan| &plan.uid == plan_execution)
        .map(|plan| plan.plan_id.clone())
}

/// A live item execution and the instant it was reached, the `time` of
/// its `ITEM_EXECUTION_CREATED_EVENT`.
#[derive(Debug, Clone, Copy)]
pub struct LiveItem<'a> {
    /// The group or task execution.
    pub record: &'a ItemRecord,
    /// When it was reached.
    pub reached: Timestamp,
}

/// The timers the live records of an execution hold, derived again from
/// the records, as a recovery after a restore arms them in place of the
/// restored ones (`docs/architecture.md` section 25.1, step 5).
///
/// `plans` are the live task plan executions and `items` the live item
/// executions. Each arms what [`stamp`] armed when it was reached: a plan
/// at its `start_time`, an item at the instant it was reached. A `planned`
/// task whose `earliest_start` is set holds the [`Slot::EarliestStart`]
/// timer that reads its gate again then. A timer due in the past is armed
/// as well, so it fires once the scheduler claims again.
///
/// # Errors
///
/// Returns an [`ArmError`] for a timing member of the definition that
/// does not compute and for a record instant that is no instant.
pub fn rederive(
    definition: &WorkPlan,
    plans: &[TaskPlanExecution],
    items: &[LiveItem<'_>],
    timeline: &Timeline,
    appointments: &dyn Appointments,
) -> Result<Vec<RecordTimers>, ArmError> {
    let mut armed = plan_timers(plans, definition, timeline, appointments)?;
    for item in items {
        let (uid, plan_execution, item_id) = match item.record {
            ItemRecord::GroupExecution(group) => {
                (&group.uid, &group.plan_execution, &group.item_id)
            }
            ItemRecord::TaskExecution(task) => (&task.uid, &task.plan_execution, &task.item_id),
        };
        let Some(specs) = plan_of(plans, plan_execution)
            .as_deref()
            .and_then(|plan_id| Specs::find(definition, plan_id, item_id))
        else {
            continue;
        };
        let mut timers = arm(&specs, item.reached, timeline, appointments)?.timers;
        // NOTE: PROC 2.0.0 draft, CHOICE_GROUP: a decided event choice waits for no branch's event.
        if let ItemRecord::GroupExecution(group) = item.record
            && group.chosen_branch.is_some()
        {
            timers.retain(|timer| !matches!(timer.slot, Slot::Branch(_)));
        }
        if let ItemRecord::TaskExecution(task) = item.record
            && task.state == TaskState::Planned
            && let Some(earliest) = task.earliest_start.as_deref()
        {
            timers.push(Timer {
                slot: Slot::EarliestStart,
                due: instant(earliest)?,
            });
        }
        if !timers.is_empty() {
            armed.push(RecordTimers {
                record: uid.clone(),
                timers,
                branches: branch_ids(&specs),
            });
        }
    }
    Ok(armed)
}

/// The `timer_fired` event of a timer of the record `item_execution`, of
/// the item `item_id`, fired at `now`.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of an invariant the event fails.
pub fn fired(
    item_execution: &HierObjectId,
    item_id: &str,
    now: &ZonedDateTime,
) -> Result<Pending, EventRefusal> {
    history::shape(
        Header::new(now, Attribution::timer()),
        StructureEventKind::TimerFired,
        Some(item_execution.clone()),
        Some(item_id.to_owned()),
        None,
    )
}

/// The `earliest_start_set` or `due_time_set` event of a relative timing
/// that set `instant` on the record `item_execution`.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of an invariant the event fails, among
/// them a kind that carries no instant.
pub fn instant_set(
    kind: StructureEventKind,
    item_execution: &HierObjectId,
    item_id: &str,
    instant: Iso8601DateTime,
    now: &ZonedDateTime,
) -> Result<Pending, EventRefusal> {
    Pending::new(StructureEvent {
        sequence: 0,
        time: Header::new(now, Attribution::system()).time().clone(),
        source: openehr_proc::draft::proc_2_0::history::event_source::EventSource::System,
        actor: None,
        reason: None,
        comment: None,
        kind,
        item_execution: Some(item_execution.clone()),
        item_id: Some(item_id.to_owned()),
        record: None,
        code: None,
        instant: Some(Box::new(instant)),
    })
}

/// Whether a reached `planned` task becomes available ("Availability").
///
/// Every event of its `start.events` has occurred, every precondition is
/// true and the time is at or after the `earliest_start` of its relative
/// timing, or of the gate of its repeat's iteration.
#[derive(Debug, Clone, Copy)]
pub struct Gate<'a> {
    /// The task's `start`.
    pub start: Option<&'a StartSpec>,
    /// The indexes of `start.events` that have occurred since the task was
    /// reached.
    pub occurred: &'a BTreeSet<usize>,
    /// Whether every member of `start.preconditions` evaluates to true;
    /// true when it has none.
    pub preconditions: bool,
    /// The window of its `start.related`, joined.
    pub window: Window,
}

impl Gate<'_> {
    /// Whether the gate is open at `now`.
    #[must_use]
    pub fn open(&self, now: Timestamp) -> bool {
        let timed = match self.window {
            Window::Waits => false,
            Window::Bounds { earliest_start, .. } => {
                earliest_start.is_none_or(|start| now >= start)
            }
            Window::Checked => true,
        };
        let Some(start) = self.start else {
            return timed;
        };
        let events = start.events.as_ref().map_or(0, Vec::len);
        let occurred = (0..events).all(|index| self.occurred.contains(&index));
        occurred && self.preconditions && timed
    }
}

/// Enables the `planned` task `task` whose gate opened at `now`, an engine
/// move caused as `attribution` says: a timer, a trigger, a notification or
/// the engine's rule.
///
/// # Errors
///
/// Returns the [`EventRefusal`] of a move the transition table refuses or
/// an attribution the move may not name.
pub fn enable(
    task: &TaskExecution,
    facts: Task,
    attribution: Attribution,
    now: &ZonedDateTime,
) -> Result<(TaskExecution, Pending), EventRefusal> {
    let header = Header::new(now, attribution);
    let (to, event) = history::transition(
        &ItemExecution {
            uid: task.uid.clone(),
            item_id: task.item_id.clone(),
            execution_number: task.execution_number,
        },
        &Move {
            item: Item::Task(facts),
            from: &task.state,
            verb: &TaskTransition::Enable,
            cause: &Cause::Engine(EngineMove::Availability),
        },
        header.clone(),
        Vec::new(),
        None,
    )?;
    let mut task = task.clone();
    task.state = to;
    if task.state == TaskState::Available {
        task.available_time = Some(Box::new(header.time().clone()));
    }
    Ok((task, event))
}
