// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The words of the plan graph's badges and repeats: what each badge of
//! the PROC 2.0.0 draft's appendix "Visual notation", "Badges" and "Event
//! kinds", says, and the words of a repeat under "Repeats and optional
//! items". A value is written as the definition writes it; an enumeration
//! value the draft does not define refuses the graph.

use ferrohealth_ui::i18n::{Arg, Locale};
use ferrohealth_ui::view::plan_graph::{Badge, BadgeRole, EventKind, Repeat, RepeatKind};
use ferrotask_operator_api::artefact::{Move, MoveKind};
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::definition::item_point::ItemPoint;
use openehr_proc::draft::proc_2_0::definition::override_policy::OverridePolicy;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::definition::plan_event::PlanEvent;
use openehr_proc::draft::proc_2_0::definition::related_timing::RelatedTiming;
use openehr_proc::draft::proc_2_0::definition::repeat_spec::RepeatSpec;
use openehr_proc::draft::proc_2_0::definition::start_spec::StartSpec;
use openehr_proc::draft::proc_2_0::definition::temporal_relationship::TemporalRelationship;
use openehr_proc::draft::proc_2_0::definition::timeout_outcome::TimeoutOutcome;
use openehr_proc::draft::proc_2_0::definition::timeout_spec::TimeoutSpec;
use openehr_proc::draft::proc_2_0::definition::timer_event::TimerEvent;
use openehr_proc::draft::proc_2_0::definition::trigger_edge::TriggerEdge;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;

use super::{Unreadable, expression};
use crate::locale::messages::Msg;
use crate::locale::{tr, tr_with};

/// The words of the badges and repeats, in the page's locale.
pub(super) struct Words<'a> {
    /// The page's locale.
    locale: &'a Locale,
}

impl<'a> Words<'a> {
    /// The words in `locale`.
    pub(super) const fn new(locale: &'a Locale) -> Self {
        Self { locale }
    }

    /// The message `msg` with its `value` filled in.
    fn with(&self, msg: Msg, value: impl Into<Arg>) -> String {
        tr_with(self.locale, msg, &[("value", value.into())])
    }

    /// The words `items` joined by the list message `msg`, one after another.
    fn listed(&self, msg: Msg, items: impl IntoIterator<Item = String>) -> String {
        items
            .into_iter()
            .reduce(|list, item| {
                tr_with(
                    self.locale,
                    msg,
                    &[("value", list.into()), ("item", item.into())],
                )
            })
            .unwrap_or_default()
    }

    /// The top left badges of `start`: one for each event, one for its
    /// preconditions, one for each related timing, and "may start early"
    /// when its `override` allows it.
    // NOTE: PROC 2.0.0 draft, "Visual notation", "Badges": the top left edge of `START_SPEC`.
    pub(super) fn start(&self, start: &StartSpec) -> Result<Vec<Badge>, Unreadable> {
        let mut badges = Vec::new();
        for event in start.events.iter().flatten() {
            let (kind, text) = self.event(event)?;
            badges.push(evented(BadgeRole::Start, kind, text));
        }
        if let Some(preconditions) = &start.preconditions {
            let written = self.listed(Msg::ListAnd, preconditions.iter().map(expression));
            badges.push(Badge::new(
                BadgeRole::Start,
                self.with(Msg::StartWhen, written),
            ));
        }
        for timing in start.related.iter().flatten() {
            let text = self.related(timing)?;
            badges.push(evented(BadgeRole::Start, EventKind::RelatedTiming, text));
        }
        if overridden(start.r#override.as_ref())? {
            badges.push(Badge::new(
                BadgeRole::Start,
                tr(self.locale, Msg::StartEarly),
            ));
        }
        Ok(badges)
    }

    /// The top middle badge of the engine moves `moves` a person
    /// confirms, `None` when there is none.
    // NOTE: PROC 2.0.0 draft, "Visual notation", "Badges": the mark follows from what the move
    // reads, and on a priority it reads "a person confirms unless authorised".
    pub(super) fn confirm<'m>(&self, moves: impl Iterator<Item = &'m Move>) -> Option<Badge> {
        let mut named: Vec<String> = Vec::new();
        for confirmed in moves.filter(|found| found.person_confirms) {
            let word = tr(
                self.locale,
                match confirmed.kind {
                    MoveKind::Start => Msg::ConfirmStart,
                    MoveKind::Exit => Msg::ConfirmExit,
                    MoveKind::Choice => Msg::ConfirmChoice,
                    MoveKind::Repeat => Msg::ConfirmRepeat,
                    MoveKind::Dispatch => Msg::ConfirmDispatch,
                    MoveKind::Priority if confirmed.authorisation_lifts => {
                        Msg::ConfirmPriorityUnlessAuthorised
                    }
                    MoveKind::Priority => Msg::ConfirmPriority,
                },
            );
            if !named.contains(&word) {
                named.push(word);
            }
        }
        (!named.is_empty()).then(|| Badge::new(BadgeRole::Confirm, named.join(", ")))
    }

    /// The badges of `timeout`: the due time at the top right and the
    /// timeout with its outcome at the bottom.
    // NOTE: PROC 2.0.0 draft, "Visual notation", "Badges": `TIMEOUT_SPEC` is the due time at
    // the top right and a stopwatch with its `outcome` at the bottom.
    pub(super) fn timeout(&self, timeout: &TimeoutSpec) -> Result<[Badge; 2], Unreadable> {
        let (event, bound) = self.bound(timeout)?;
        let due = Badge {
            event,
            ..Badge::new(BadgeRole::Due { overdue: false }, bound.clone())
        };
        let ends = Badge {
            outcome: Some(self.timeout_outcome(timeout)?),
            ..Badge::new(BadgeRole::Timeout, bound)
        };
        Ok([due, ends])
    }

    /// The bottom badge of a dispatch task's `callback_timeout`.
    // NOTE: PROC 2.0.0 draft, "Visual notation", "Badges": a stopwatch with "callback" and the
    // bound and outcome.
    pub(super) fn callback(&self, timeout: &TimeoutSpec) -> Result<Badge, Unreadable> {
        let (_, bound) = self.bound(timeout)?;
        Ok(Badge {
            outcome: Some(self.timeout_outcome(timeout)?),
            ..Badge::new(BadgeRole::Timeout, self.with(Msg::TimeoutCallback, bound))
        })
    }

    /// The bottom badges of `exit`: one for each event and one for its
    /// condition, each with its outcome and hold.
    // NOTE: PROC 2.0.0 draft, "EXIT_SPEC class": `interrupting` is False and `outcome` is
    // `cancelled` when absent.
    pub(super) fn exit(&self, exit: &ExitSpec) -> Result<Vec<Badge>, Unreadable> {
        let role = BadgeRole::Exit {
            interrupting: exit.interrupting.unwrap_or(false),
        };
        let mut outcome = tr(
            self.locale,
            match &exit.outcome {
                None | Some(ExitOutcome::Cancelled) => Msg::OutcomeCancelled,
                Some(ExitOutcome::Completed) => Msg::OutcomeCompleted,
                Some(ExitOutcome::Abandoned) => Msg::OutcomeAbandoned,
                Some(ExitOutcome::Other(_)) => return Err(Unreadable::Definition),
            },
        );
        if let Some(hold) = &exit.hold {
            outcome = tr_with(
                self.locale,
                Msg::OutcomeHeld,
                &[
                    ("value", outcome.into()),
                    ("hold", hold.value.clone().into()),
                ],
            );
        }
        let mut badges = Vec::new();
        for event in exit.events.iter().flatten() {
            let (kind, text) = self.event(event)?;
            badges.push(Badge {
                outcome: Some(outcome.clone()),
                ..evented(role, kind, text)
            });
        }
        if let Some(condition) = &exit.condition {
            badges.push(Badge {
                outcome: Some(outcome),
                ..Badge::new(role, self.with(Msg::StartWhen, expression(condition)))
            });
        }
        Ok(badges)
    }

    /// The repeat of `repeat`: iterations, or instances when `parallel` is
    /// True, with its rule in words.
    // NOTE: PROC 2.0.0 draft, "Visual notation", "Repeats and optional items": the words of
    // iterations and of instances, then `min_count`, `until` and `until_condition`.
    pub(super) fn repeat(&self, repeat: &RepeatSpec) -> Result<Repeat, Unreadable> {
        let count = |n: i32| n.to_string();
        let mut parts = Vec::new();
        let kind = if repeat.parallel == Some(true) {
            let instances = match (&repeat.instances, repeat.max_count) {
                (Some(instances), _) => Some(expression(instances)),
                (None, Some(most)) => Some(count(most)),
                (None, None) => None,
            };
            if let Some(instances) = &instances {
                parts.push(self.with(Msg::RepeatInstances, instances.clone()));
            }
            if let (Some(join), Some(instances)) = (repeat.join_count, instances) {
                parts.push(tr_with(
                    self.locale,
                    Msg::RepeatJoin,
                    &[("count", count(join).into()), ("value", instances.into())],
                ));
            }
            RepeatKind::Instances
        } else {
            if let Some(period) = &repeat.period {
                parts.push(self.with(Msg::RepeatEvery, period.value.clone()));
            }
            if let Some(schedule) = &repeat.schedule {
                parts.push(self.with(Msg::RepeatOn, schedule.value.value.clone()));
            }
            if let Some(most) = repeat.max_count {
                parts.push(self.with(Msg::RepeatTimes, count(most)));
            }
            RepeatKind::Iterations
        };
        if let Some(least) = repeat.min_count {
            parts.push(self.with(Msg::RepeatAtLeast, count(least)));
        }
        if let Some(until) = &repeat.until {
            parts.push(self.with(Msg::RepeatUntil, self.event(until)?.1));
        }
        if let Some(until) = &repeat.until_condition {
            parts.push(self.with(Msg::RepeatUntil, expression(until)));
        }
        if parts.is_empty() {
            parts.push(tr(self.locale, Msg::RepeatAgain));
        }
        Ok(Repeat {
            kind,
            rule: parts.join(", "),
            count: None,
        })
    }

    /// The kind and words of `event`.
    // NOTE: PROC 2.0.0 draft, "Visual notation", "Event kinds": the icon and words of each
    // `PLAN_EVENT` class.
    pub(super) fn event(&self, event: &PlanEvent) -> Result<(EventKind, String), Unreadable> {
        Ok(match event {
            PlanEvent::TimelineEvent(timeline) => (
                EventKind::Timeline,
                self.timeline(
                    &timeline.offset.value,
                    timeline
                        .time_of_day
                        .as_ref()
                        .map(|time| time.value.as_str()),
                ),
            ),
            PlanEvent::ClockEvent(clock) => (EventKind::Clock, clock.schedule.value.value.clone()),
            PlanEvent::DurationEvent(duration) => (
                EventKind::Duration,
                self.with(Msg::EventDuration, duration.duration.value.clone()),
            ),
            PlanEvent::AppointmentEvent(appointment) => (
                EventKind::Appointment,
                self.appointment(
                    &appointment.point,
                    appointment
                        .offset
                        .as_ref()
                        .map(|offset| offset.value.as_str()),
                )?,
            ),
            PlanEvent::StateTrigger(trigger) => {
                let condition = expression(&trigger.condition);
                let text = match &trigger.edge {
                    None | Some(TriggerEdge::BecomesTrue) => self.with(Msg::StartWhen, condition),
                    Some(TriggerEdge::IsTrue) => self.with(Msg::EventAlreadyTrue, condition),
                    Some(TriggerEdge::Other(_)) => return Err(Unreadable::Definition),
                };
                (EventKind::StateTrigger, text)
            }
            PlanEvent::NotificationEvent(notification) => {
                let kind = notification.kind.value.clone();
                let text = match notification.from.as_ref().and_then(performer) {
                    Some(from) => tr_with(
                        self.locale,
                        Msg::EventNotificationFrom,
                        &[("value", kind.into()), ("from", from.into())],
                    ),
                    None => kind,
                };
                (EventKind::Notification, text)
            }
            PlanEvent::ItemEvent(item) => {
                let states = item
                    .states
                    .iter()
                    .map(|state| match state {
                        TaskState::Other(_) => Err(Unreadable::Definition),
                        known => Ok(known.as_str().to_owned()),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let states = self.listed(Msg::ListOr, states);
                let text = tr_with(
                    self.locale,
                    Msg::EventItem,
                    &[
                        ("item", item.item_id.clone().into()),
                        ("value", states.into()),
                    ],
                );
                (EventKind::ItemEvent, text)
            }
        })
    }

    /// The words of a timeline offset `offset` at the time of day `time`.
    fn timeline(&self, offset: &str, time: Option<&str>) -> String {
        match time {
            Some(time) => tr_with(
                self.locale,
                Msg::EventTimelineAt,
                &[
                    ("value", offset.to_owned().into()),
                    ("time", time.to_owned().into()),
                ],
            ),
            None => self.with(Msg::EventTimeline, offset.to_owned()),
        }
    }

    /// The words of an appointment's `point`, `offset` from it.
    fn appointment(&self, point: &ItemPoint, offset: Option<&str>) -> Result<String, Unreadable> {
        let point = tr(
            self.locale,
            match point {
                ItemPoint::Start => Msg::PointStart,
                ItemPoint::End => Msg::PointEnd,
                ItemPoint::Other(_) => return Err(Unreadable::Definition),
            },
        );
        Ok(match offset {
            Some(offset) => tr_with(
                self.locale,
                Msg::EventAppointmentOffset,
                &[("value", offset.to_owned().into()), ("point", point.into())],
            ),
            None => self.with(Msg::EventAppointment, point),
        })
    }

    /// The words of `timing`: its window, its relation and the item it
    /// names.
    // NOTE: PROC 2.0.0 draft, "RELATED_TIMING class": the window between `offset_min` and
    // `offset_max` from a point of the item `target_id` names.
    fn related(&self, timing: &RelatedTiming) -> Result<String, Unreadable> {
        let window = match (&timing.offset_min, &timing.offset_max) {
            (Some(least), Some(most)) => tr_with(
                self.locale,
                Msg::TimingWindow,
                &[
                    ("value", least.value.clone().into()),
                    ("most", most.value.clone().into()),
                ],
            ),
            (Some(least), None) => self.with(Msg::TimingAtLeast, least.value.clone()),
            (None, Some(most)) => self.with(Msg::TimingAtMost, most.value.clone()),
            (None, None) => tr(self.locale, Msg::TimingAny),
        };
        let relation = match timing.relationship {
            TemporalRelationship::BeforeStart => Msg::TimingBeforeStart,
            TemporalRelationship::BeforeEnd => Msg::TimingBeforeEnd,
            TemporalRelationship::ConcurrentWithStart => Msg::TimingWithStart,
            TemporalRelationship::ConcurrentWithEnd => Msg::TimingWithEnd,
            TemporalRelationship::AfterStart => Msg::TimingAfterStart,
            TemporalRelationship::AfterEnd => Msg::TimingAfterEnd,
            TemporalRelationship::Other(_) => return Err(Unreadable::Definition),
        };
        Ok(tr_with(
            self.locale,
            relation,
            &[
                ("value", window.into()),
                ("item", timing.target_id.clone().into()),
            ],
        ))
    }

    /// The event kind and words of the bound of `timeout`: `after` from
    /// when the item is reached, or its `at` event.
    fn bound(&self, timeout: &TimeoutSpec) -> Result<(Option<EventKind>, String), Unreadable> {
        match (&timeout.after, timeout.at.as_deref()) {
            (Some(after), _) => Ok((None, self.with(Msg::DueAfter, after.value.clone()))),
            (None, Some(at)) => {
                let event = match at {
                    TimerEvent::AppointmentEvent(event) => {
                        PlanEvent::AppointmentEvent(event.clone())
                    }
                    TimerEvent::ClockEvent(event) => PlanEvent::ClockEvent(event.clone()),
                    TimerEvent::DurationEvent(event) => PlanEvent::DurationEvent(event.clone()),
                    TimerEvent::TimelineEvent(event) => PlanEvent::TimelineEvent(event.clone()),
                };
                let (kind, text) = self.event(&event)?;
                Ok((Some(kind), text))
            }
            (None, None) => Err(Unreadable::Definition),
        }
    }

    /// The words of the `outcome` of `timeout`, "notify" naming its
    /// `notify` performer.
    fn timeout_outcome(&self, timeout: &TimeoutSpec) -> Result<String, Unreadable> {
        Ok(match &timeout.outcome {
            TimeoutOutcome::Abandon => tr(self.locale, Msg::OutcomeAbandon),
            TimeoutOutcome::Fail => tr(self.locale, Msg::OutcomeFail),
            TimeoutOutcome::Notify => match timeout.notify.as_ref().and_then(performer) {
                Some(whom) => self.with(Msg::OutcomeNotifyWhom, whom),
                None => tr(self.locale, Msg::OutcomeNotify),
            },
            TimeoutOutcome::Other(_) => return Err(Unreadable::Definition),
        })
    }
}

/// A badge of `role` waiting for an event of `kind`, saying `text`.
fn evented(role: BadgeRole, kind: EventKind, text: String) -> Badge {
    Badge {
        event: Some(kind),
        ..Badge::new(role, text)
    }
}

/// Whether `policy` lets a person override the engine; absent is
/// `prohibited`.
// NOTE: PROC 2.0.0 draft, "OVERRIDE_POLICY": absent reads as `prohibited`.
pub(super) fn overridden(policy: Option<&OverridePolicy>) -> Result<bool, Unreadable> {
    match policy {
        None | Some(OverridePolicy::Prohibited) => Ok(false),
        Some(OverridePolicy::WithReason | OverridePolicy::Allowed) => Ok(true),
        Some(OverridePolicy::Other(_)) => Err(Unreadable::Definition),
    }
}

/// The words of `spec` as the definition writes them: its roles, else its
/// function, its location or its party expression.
fn performer(spec: &PerformerSpec) -> Option<String> {
    let roles: Vec<&str> = spec
        .roles
        .iter()
        .flatten()
        .map(|role| role.value.as_str())
        .collect();
    if !roles.is_empty() {
        return Some(roles.join(", "));
    }
    spec.function
        .as_ref()
        .or(spec.location.as_ref())
        .map(|coded| coded.value.clone())
        .or_else(|| spec.party.as_deref().map(expression))
}
