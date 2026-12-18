// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Starting, ending, bounding and repeating an item, its relative timing
//! and its events (PROC 2.0.0 draft, "Timing and events").

use std::collections::BTreeSet;

use ferrotask_operator_api::artefact::MoveKind;
use openehr_proc::draft::proc_2_0::definition::appointment_event::AppointmentEvent;
use openehr_proc::draft::proc_2_0::definition::confirmation_policy::ConfirmationPolicy;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::exit_spec::ExitSpec;
use openehr_proc::draft::proc_2_0::definition::item_point::ItemPoint;
use openehr_proc::draft::proc_2_0::definition::override_policy::OverridePolicy;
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
use openehr_rm::v1_2::data_types::time_specification::dv_periodic_time_specification::DvPeriodicTimeSpecification;

use crate::rules::expressions::Span;
use crate::rules::items::expression_type;
use crate::rules::{Checker, closed};

/// The shortest and longest calendar month, in calendar days.
const MONTH_DAYS: (i64, i64) = (28, 31);

/// A calendar day's nominal length, and how far a span of calendar days
/// may differ from it across a daylight saving change, in seconds.
const DAY: f64 = 86_400.0;
const SHIFT: f64 = 3_600.0;

impl Checker<'_> {
    pub(super) fn start(&mut self, start: &StartSpec, holder: &str) {
        closed!(
            self,
            "override",
            "OVERRIDE_POLICY",
            opt start.r#override.as_ref(),
            OverridePolicy
        );
        closed!(
            self,
            "confirmation",
            "CONFIRMATION_POLICY",
            opt start.confirmation.as_ref(),
            ConfirmationPolicy
        );
        if start.events.is_none() && start.preconditions.is_none() && start.related.is_none() {
            self.invariant("START_SPEC", "Inv_not_empty");
        }
        if let Some(events) = &start.events {
            self.confirming(MoveKind::Start, start.confirmation.as_ref(), |checker| {
                checker.events(events, holder);
            });
        }
        if let Some(preconditions) = &start.preconditions {
            let reads = self.at("preconditions", |checker| {
                let mut reads = BTreeSet::new();
                for (index, precondition) in preconditions.iter().enumerate() {
                    reads.extend(
                        checker.at(index, |checker| checker.boolean_expression(precondition)),
                    );
                }
                reads
            });
            self.confirmed(MoveKind::Start, start.confirmation.as_ref(), &reads);
        }
        if let Some(related) = &start.related {
            self.at("related", |checker| {
                for (index, timing) in related.iter().enumerate() {
                    checker.at(index, |checker| checker.related(timing, holder));
                }
            });
        }
    }

    pub(super) fn exit(&mut self, exit: &ExitSpec, holder: &str) {
        closed!(self, "outcome", "EXIT_OUTCOME", opt exit.outcome.as_ref(), ExitOutcome);
        closed!(
            self,
            "confirmation",
            "CONFIRMATION_POLICY",
            opt exit.confirmation.as_ref(),
            ConfirmationPolicy
        );
        if exit.events.is_none() && exit.condition.is_none() {
            self.invariant("EXIT_SPEC", "Inv_not_empty");
        }
        if exit.hold.is_some() && exit.interrupting != Some(true) {
            self.invariant_at("hold", "EXIT_SPEC", "Inv_hold_interrupting");
        }
        if let Some(hold) = &exit.hold {
            self.duration("hold", hold);
        }
        if let Some(events) = &exit.events {
            self.confirming(MoveKind::Exit, exit.confirmation.as_ref(), |checker| {
                checker.events(events, holder);
            });
        }
        if let Some(condition) = &exit.condition {
            let reads = self.at("condition", |checker| checker.boolean_expression(condition));
            self.confirmed(MoveKind::Exit, exit.confirmation.as_ref(), &reads);
        }
    }

    pub(super) fn timeout(&mut self, timeout: &TimeoutSpec) {
        closed!(
            self,
            "outcome",
            "TIMEOUT_OUTCOME",
            timeout.outcome,
            TimeoutOutcome
        );
        if timeout.after.is_some() == timeout.at.is_some() {
            self.invariant("TIMEOUT_SPEC", "Inv_one_bound");
        }
        if let Some(after) = &timeout.after {
            self.duration("after", after);
        }
        if let Some(at) = &timeout.at {
            self.at("at", |checker| checker.timer_event(at));
        }
        if let Some(notify) = &timeout.notify {
            self.at("notify", |checker| checker.performer(notify));
        }
    }

    /// The `REPEAT_SPEC` invariants; binds the repeat's instance variable
    /// and patient focus for the item, which the caller unwinds.
    pub(super) fn repeat(&mut self, repeat: &RepeatSpec, holder: &str) {
        if repeat.period.is_some() && repeat.schedule.is_some() {
            self.invariant("REPEAT_SPEC", "Inv_period_or_schedule");
        }
        let parallel = repeat.parallel == Some(true);
        if repeat.instances.is_some() && !parallel {
            self.invariant_at("instances", "REPEAT_SPEC", "Inv_instances_parallel");
        }
        if parallel && repeat.instances.is_none() && repeat.max_count.is_none() {
            self.invariant_at("parallel", "REPEAT_SPEC", "Inv_parallel_bounded");
        }
        let counts_valid = repeat.min_count.is_none_or(|n| n >= 0)
            && repeat.max_count.is_none_or(|n| n >= 0)
            && match (repeat.min_count, repeat.max_count) {
                (Some(min), Some(max)) => min <= max,
                _ => true,
            };
        if !counts_valid {
            self.invariant("REPEAT_SPEC", "Inv_counts");
        }
        if let Some(join) = repeat.join_count
            && (!parallel || join < 1 || repeat.max_count.is_some_and(|max| join > max))
        {
            self.invariant_at("join_count", "REPEAT_SPEC", "Inv_join_count");
        }
        if let Some(period) = &repeat.period {
            self.duration("period", period);
        }
        if let Some(schedule) = &repeat.schedule {
            self.periodic("schedule", schedule);
        }
        if let Some(until) = &repeat.until {
            self.at("until", |checker| checker.plan_event(until, holder));
        }
        if let Some(condition) = &repeat.until_condition {
            self.at("until_condition", |checker| {
                checker.boolean_expression(condition);
            });
        }
        let instances_type = repeat.instances.as_deref().map(|instances| {
            self.at("instances", |checker| {
                checker.context_expression(instances, None);
            });
            expression_type(instances).unwrap_or_default().to_owned()
        });
        let item_type = instances_type
            .as_deref()
            .and_then(|ty| ty.strip_prefix("List<")?.strip_suffix('>'))
            .map(str::to_owned);
        if let Some(variable) = &repeat.instance_variable {
            match &item_type {
                Some(item) => self.bound.push((variable.clone(), item.clone())),
                None => {
                    self.invariant_at("instance_variable", "REPEAT_SPEC", "Inv_instance_variable");
                }
            }
        }
        if repeat.instance_is_focus == Some(true) {
            if item_type.as_deref() == Some("PARTY_REF") {
                self.focused += 1;
            } else {
                self.invariant_at("instance_is_focus", "REPEAT_SPEC", "Inv_focus_from_list");
            }
        }
    }

    /// `REPEAT_SPEC.Inv_periodic_schedule` and `CLOCK_EVENT`'s schedule: a
    /// periodic time specification in the PIVL formalism.
    fn periodic(&mut self, segment: &str, schedule: &DvPeriodicTimeSpecification) {
        // NOTE: RM DV_PERIODIC_TIME_SPECIFICATION: the formalism `HL7:PIVL`
        // names a periodic interval; `HL7:EIVL` an event-related one.
        if schedule.value.formalism != "HL7:PIVL" {
            self.invariant_at(segment, "REPEAT_SPEC", "Inv_periodic_schedule");
        }
    }

    /// The `RELATED_TIMING` invariants and `WORK_PLAN.Inv_relations_resolve`.
    fn related(&mut self, timing: &RelatedTiming, holder: &str) {
        closed!(
            self,
            "relationship",
            "TEMPORAL_RELATIONSHIP",
            timing.relationship,
            TemporalRelationship
        );
        let target = timing.target_id.as_str();
        match self.item_plan.get(target) {
            None => self.invariant_at("target_id", "WORK_PLAN", "Inv_relations_resolve"),
            Some(plan) if Some(plan.as_str()) != self.holder_plan(holder) => {
                self.invariant_at("target_id", "RELATED_TIMING", "Inv_same_plan");
            }
            Some(_) if target == holder => {
                self.invariant_at("target_id", "RELATED_TIMING", "Inv_not_self");
            }
            Some(_) => {}
        }
        let min = timing
            .offset_min
            .as_deref()
            .and_then(|d| self.duration("offset_min", d));
        let max = timing
            .offset_max
            .as_deref()
            .and_then(|d| self.duration("offset_max", d));
        if min.is_some_and(|d| d.negative) || max.is_some_and(|d| d.negative) {
            self.invariant("RELATED_TIMING", "Inv_offset_not_negative");
        } else if let (Some(min), Some(max)) = (min, max)
            && !ordered(min, max)
        {
            self.invariant("RELATED_TIMING", "Inv_offset_ordered");
        }
    }

    fn events(&mut self, events: &[PlanEvent], holder: &str) {
        self.at("events", |checker| {
            for (index, event) in events.iter().enumerate() {
                checker.at(index, |checker| checker.plan_event(event, holder));
            }
        });
    }

    pub(super) fn plan_event(&mut self, event: &PlanEvent, holder: &str) {
        match event {
            PlanEvent::AppointmentEvent(e) => self.appointment(e),
            PlanEvent::ClockEvent(e) => self.periodic("schedule", &e.schedule),
            PlanEvent::DurationEvent(e) => {
                self.duration("duration", &e.duration);
            }
            PlanEvent::TimelineEvent(e) => {
                self.duration("offset", &e.offset);
            }
            PlanEvent::ItemEvent(e) => {
                let resolves = self.item_plan.get(&e.item_id).is_some_and(|plan| {
                    e.item_id != holder && Some(plan.as_str()) == self.holder_plan(holder)
                });
                if !resolves {
                    self.invariant_at("item_id", "WORK_PLAN", "Inv_item_events_resolve");
                }
                self.at("states", |checker| {
                    for (index, state) in e.states.iter().enumerate() {
                        closed!(checker, index, "TASK_STATE", *state, TaskState);
                    }
                });
                if e.states.contains(&TaskState::Planned) {
                    self.invariant_at("states", "ITEM_EVENT", "Inv_states_entered");
                }
            }
            PlanEvent::NotificationEvent(e) => {
                if let Some(from) = &e.from {
                    self.at("from", |checker| checker.performer(from));
                }
            }
            PlanEvent::StateTrigger(e) => {
                closed!(self, "edge", "TRIGGER_EDGE", opt e.edge.as_ref(), TriggerEdge);
                let reads = self.at("condition", |checker| {
                    checker.boolean_expression(&e.condition)
                });
                let policy = e.confirmation.clone().or_else(|| self.confirmation.clone());
                self.confirmed(self.trigger, policy.as_ref(), &reads);
                self.trigger_reads.extend(reads);
            }
        }
    }

    fn appointment(&mut self, e: &AppointmentEvent) {
        closed!(self, "point", "ITEM_POINT", e.point, ItemPoint);
        self.at("appointment", |checker| {
            checker.context_expression(&e.appointment, Some("OBJECT_REF"));
        });
        if let Some(offset) = &e.offset {
            self.duration("offset", offset);
        }
    }

    /// The task plan the item or task plan `holder` belongs to.
    fn holder_plan<'h>(&'h self, holder: &'h str) -> Option<&'h str> {
        match self.item_plan.get(holder) {
            Some(plan) => Some(plan),
            None => self.plan_ids.contains(holder).then_some(holder),
        }
    }

    fn timer_event(&mut self, event: &TimerEvent) {
        match event {
            TimerEvent::AppointmentEvent(e) => self.appointment(e),
            TimerEvent::ClockEvent(e) => self.periodic("schedule", &e.schedule),
            TimerEvent::DurationEvent(e) => {
                self.duration("duration", &e.duration);
            }
            TimerEvent::TimelineEvent(e) => {
                self.duration("offset", &e.offset);
            }
        }
    }
}

/// Whether `plus(t, min) <= plus(t, max)` for every instant `t`.
///
/// No specification governs the decision procedure: our own design. The
/// difference `max - min` is taken per unit. Months and days are calendar
/// units, compared in calendar days with each month at its shortest when it
/// adds and its longest when it takes away. Calendar days and exact seconds
/// are compared with the calendar days lasting their nominal length less or
/// more one daylight saving shift, whichever is worse.
fn ordered(min: Span, max: Span) -> bool {
    let months = max.months.saturating_sub(min.months);
    let month = if months >= 0 {
        MONTH_DAYS.0
    } else {
        MONTH_DAYS.1
    };
    let calendar = months
        .saturating_mul(month)
        .saturating_add(max.days.saturating_sub(min.days));
    let seconds = max.seconds - min.seconds;
    let Ok(calendar_days) = i32::try_from(calendar) else {
        return calendar > 0;
    };
    let elapsed = f64::from(calendar_days).mul_add(DAY, -SHIFT) + seconds;
    match calendar.cmp(&0) {
        std::cmp::Ordering::Equal => seconds >= 0.0,
        std::cmp::Ordering::Greater => seconds >= 0.0 || elapsed >= 0.0,
        std::cmp::Ordering::Less => seconds >= 0.0 && elapsed >= 0.0,
    }
}
