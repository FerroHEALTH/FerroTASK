// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The events an item waits for that are no timers (PROC 2.0.0 draft,
//! "Events"): `ITEM_EVENT`, `NOTIFICATION_EVENT`, and the re-arming of an
//! `APPOINTMENT_EVENT` when its appointment moves.
//!
//! [`item_events`] names the events of a waiting item that the move of
//! another item's most recent execution into a state makes occur,
//! [`until_occurs`] whether such a move makes a repeat's `until` occur, and
//! [`at_arming`] those that occur when the item is reached because that
//! execution already is in one of their states. [`notify`] is the
//! `notify` operation: a notification of a kind makes every armed
//! `NOTIFICATION_EVENT` of that kind occur whose `from` admits the
//! poster, it is refused when no such event admits the poster, and one
//! posted while no item waits for it is recorded and makes nothing occur.
//! [`appointment_moved`] gives the new instants of the timers of an item
//! whose `APPOINTMENT_EVENT` names an appointment the scheduling system
//! moved. Each event occurs once per arming, as a timer fires once.

use jiff::{Timestamp, ZonedDateTime};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::party_ref::PartyRef;
use openehr_proc::draft::proc_2_0::definition::appointment_event::AppointmentEvent;
use openehr_proc::draft::proc_2_0::definition::item_event::ItemEvent;
use openehr_proc::draft::proc_2_0::definition::notification_event::NotificationEvent;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::definition::plan_event::PlanEvent;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::timer_event::TimerEvent;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::history::occurrence_kind::OccurrenceKind;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;

use super::{Appointments, ArmError, Slot, Specs, Timeline, Timer, arm};
use crate::history::{self, Attribution, EventRefusal, Header, Occurrence, Pending};

/// The events of `specs`' `start`, `exit` and event choice branches, with
/// the slot each holds.
fn events<'a>(specs: &Specs<'a>) -> impl Iterator<Item = (Slot, &'a PlanEvent)> {
    let start = specs
        .start
        .and_then(|start| start.events.as_ref())
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, event)| (Slot::Start(index), event));
    let exit = specs
        .exit
        .and_then(|exit| exit.events.as_ref())
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, event)| (Slot::Exit(index), event));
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
    start.chain(exit).chain(branches)
}

fn names(event: &ItemEvent, item_id: &str, state: &TaskState) -> bool {
    event.item_id == item_id && event.states.iter().any(|named| named == state)
}

/// The slots of a waiting item whose `ITEM_EVENT` a move of `item_id`
/// makes occur.
///
/// The waiting item has timing members `specs`, and the most recent
/// execution of `item_id` in the same task plan execution enters `state`,
/// by a transition or, for a group, by its aggregate state.
#[must_use]
pub fn item_events(specs: &Specs<'_>, item_id: &str, state: &TaskState) -> Vec<Slot> {
    events(specs)
        .filter_map(|(slot, event)| match event {
            PlanEvent::ItemEvent(event) if names(event, item_id, state) => Some(slot),
            _ => None,
        })
        .collect()
}

/// Whether the move of the most recent execution of `item_id` into `state`
/// makes `repeat`'s `until` occur, an `ITEM_EVENT` that names it.
#[must_use]
pub fn until_occurs(repeat: &RepeatSpec, item_id: &str, state: &TaskState) -> bool {
    matches!(
        repeat.until.as_deref(),
        Some(PlanEvent::ItemEvent(event)) if names(event, item_id, state)
    )
}

/// The slots of an item reached now whose `ITEM_EVENT` occurs at arming.
///
/// The item has timing members `specs`, and the most recent execution of
/// the event's item, as `latest` gives it by item id, already is in one of
/// the event's states.
#[must_use]
pub fn at_arming(specs: &Specs<'_>, latest: &dyn Fn(&str) -> Option<TaskState>) -> Vec<Slot> {
    events(specs)
        .filter_map(|(slot, event)| match event {
            PlanEvent::ItemEvent(event) => latest(&event.item_id)
                .filter(|state| names(event, &event.item_id, state))
                .map(|_| slot),
            _ => None,
        })
        .collect()
}

/// The party that posts a notification, as the deployment knows it.
#[derive(Debug, Clone, Copy)]
pub struct Poster<'a> {
    /// The roles it holds.
    pub roles: &'a [DvCodedText],
    /// Its function, as RM `PARTICIPATION._function_`.
    pub function: Option<&'a DvCodedText>,
    /// Its care setting or unit.
    pub location: Option<&'a DvCodedText>,
    /// Its organisation.
    pub organisation: Option<&'a PartyRef>,
    /// The party itself.
    pub party: Option<&'a PartyRef>,
}

/// Whether two coded texts carry the same code of the same terminology.
fn same_code(a: &DvCodedText, b: &DvCodedText) -> bool {
    a.defining_code.terminology_id.value == b.defining_code.terminology_id.value
        && a.defining_code.code_string == b.defining_code.code_string
}

fn same_party(a: &PartyRef, b: &PartyRef) -> bool {
    a.namespace == b.namespace && a.id == b.id
}

/// Whether `from` admits `poster`: every attribute `from` names matches,
/// a role by any of `roles`. `party` is the value of `from.party`
/// evaluated for this execution, when `from` names one.
#[must_use]
pub fn admits(from: &PerformerSpec, poster: &Poster<'_>, party: Option<&PartyRef>) -> bool {
    let roles = from.roles.as_ref().is_none_or(|roles| {
        roles
            .iter()
            .any(|role| poster.roles.iter().any(|held| same_code(role, held)))
    });
    let coded = |wanted: Option<&DvCodedText>, held: Option<&DvCodedText>| {
        wanted.is_none_or(|wanted| held.is_some_and(|held| same_code(wanted, held)))
    };
    let named = |wanted: Option<&PartyRef>, held: Option<&PartyRef>| {
        wanted.is_none_or(|wanted| held.is_some_and(|held| same_party(wanted, held)))
    };
    let party_named = from.party.is_none()
        || matches!((party, poster.party), (Some(wanted), Some(held)) if same_party(wanted, held));
    roles
        && coded(from.function.as_deref(), poster.function)
        && coded(from.location.as_deref(), poster.location)
        && named(from.organisation.as_deref(), poster.organisation)
        && party_named
}

/// One item reached and open, with what its `NOTIFICATION_EVENT`s need.
#[derive(Debug, Clone, Copy)]
pub struct Waiting<'a> {
    /// The item execution.
    pub record: &'a HierObjectId,
    /// Its item.
    pub item_id: &'a str,
    /// Its timing members.
    pub specs: Specs<'a>,
    /// The value of a `from.party` expression of its events, evaluated for
    /// the execution.
    pub party: Option<&'a PartyRef>,
}

/// A notification the `notify` operation refuses.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum NotifyRefusal {
    /// An item waits for a notification of the kind, and the `from` of
    /// none of its events admits the poster.
    #[error("the poster is not allowed by the event's from")]
    NotAllowed,
    /// An event the history model refuses.
    #[error(transparent)]
    Event(#[from] EventRefusal),
}

/// What a notification did.
#[derive(Debug, Clone, PartialEq)]
pub struct Notified {
    /// Its `notification_received` event.
    pub event: Pending,
    /// The events it made occur: the record, the item and the slot.
    pub occurred: Vec<(HierObjectId, String, Slot)>,
}

fn of_kind<'a>(
    waiting: &'a Waiting<'a>,
    kind: &'a DvCodedText,
) -> impl Iterator<Item = (Slot, &'a NotificationEvent)> + 'a {
    events(&waiting.specs).filter_map(move |(slot, event)| match event {
        PlanEvent::NotificationEvent(event) if same_code(&event.kind, kind) => Some((slot, event)),
        _ => None,
    })
}

/// The `notify` operation: a notification of `kind` by `poster` at `now`,
/// with the coded `reason` the poster gave, to an execution whose open
/// items are `waiting`.
///
/// Every armed `NOTIFICATION_EVENT` of `kind` whose `from` admits the
/// poster occurs, an absent `from` admitting any party with access to the
/// execution. The notification is recorded as `notification_received` in
/// any case, so one posted before an item is reached is in the history and
/// satisfies no later wait.
///
/// # Errors
///
/// Returns [`NotifyRefusal::NotAllowed`] when an item waits for the kind
/// and no event of it admits the poster.
pub fn notify(
    kind: &DvCodedText,
    poster: &Poster<'_>,
    attribution: Attribution,
    reason: Option<&DvCodedText>,
    waiting: &[Waiting<'_>],
    now: &ZonedDateTime,
) -> Result<Notified, NotifyRefusal> {
    let mut armed = false;
    let mut occurred = Vec::new();
    for item in waiting {
        for (slot, event) in of_kind(item, kind) {
            armed = true;
            if event
                .from
                .as_ref()
                .is_none_or(|from| admits(from, poster, item.party))
            {
                occurred.push((item.record.clone(), item.item_id.to_owned(), slot));
            }
        }
    }
    if armed && occurred.is_empty() {
        return Err(NotifyRefusal::NotAllowed);
    }
    let header = Header::new(now, attribution);
    let header = match reason {
        Some(reason) => header.with_reason(reason.clone()),
        None => header,
    };
    let event = history::occurrence(
        header,
        Occurrence {
            notification: Some(kind.clone()),
            ..Occurrence::of(OccurrenceKind::Notification)
        },
    )?;
    Ok(Notified { event, occurred })
}

/// The new timers of an item with timing members `specs`, reached at
/// `reached`, for each of its events that names a moved appointment, as
/// `moved` selects them and `appointments` now gives their points.
///
/// The caller disarms the timers of the same slots and arms these.
///
/// # Errors
///
/// Returns an [`ArmError`] for an instant that cannot be computed.
pub fn appointment_moved(
    specs: &Specs<'_>,
    reached: Timestamp,
    timeline: &Timeline,
    appointments: &dyn Appointments,
    moved: &dyn Fn(&AppointmentEvent) -> bool,
) -> Result<Vec<Timer>, ArmError> {
    let slots: Vec<Slot> = events(specs)
        .filter_map(|(slot, event)| match event {
            PlanEvent::AppointmentEvent(event) if moved(event) => Some(slot),
            _ => None,
        })
        .chain(
            specs
                .timeout
                .and_then(|timeout| timeout.at.as_deref())
                .and_then(|at| match at {
                    TimerEvent::AppointmentEvent(event) if moved(event) => Some(Slot::Timeout),
                    _ => None,
                }),
        )
        .collect();
    Ok(arm(specs, reached, timeline, appointments)?
        .timers
        .into_iter()
        .filter(|timer| slots.contains(&timer.slot))
        .collect())
}

/// Whether a timing member of `specs` waits for an `APPOINTMENT_EVENT`: an
/// event of its `start`, `exit` or event choice branches, or its timeout's
/// `at`.
#[must_use]
pub fn names_appointment(specs: &Specs<'_>) -> bool {
    events(specs).any(|(_, event)| matches!(event, PlanEvent::AppointmentEvent(_)))
        || specs
            .timeout
            .and_then(|timeout| timeout.at.as_deref())
            .is_some_and(|at| matches!(at, TimerEvent::AppointmentEvent(_)))
}

/// Whether any task plan or item of `definition` waits for an
/// `APPOINTMENT_EVENT`, so arming it reads the appointments an execution
/// was told of.
#[must_use]
pub fn names_appointments(definition: &WorkPlan) -> bool {
    let mut items: Vec<&PlanItem> = Vec::new();
    for plan in &definition.plans {
        if names_appointment(&Specs::of_plan(plan))
            || names_appointment(&Specs::of_group(&plan.body))
        {
            return true;
        }
        items.extend(plan.body.members.iter());
        items.extend(
            plan.body
                .discretionary_items
                .iter()
                .flatten()
                .map(|offer| offer.item.as_ref()),
        );
    }
    while let Some(item) = items.pop() {
        if names_appointment(&Specs::of(item)) {
            return true;
        }
        match item {
            PlanItem::TaskGroup(group) => {
                items.extend(group.members.iter());
                items.extend(
                    group
                        .discretionary_items
                        .iter()
                        .flatten()
                        .map(|offer| offer.item.as_ref()),
                );
            }
            PlanItem::ChoiceGroup(choice) => {
                items.extend(choice.branches.iter().map(|branch| branch.body.as_ref()));
            }
            _ => {}
        }
    }
    false
}
