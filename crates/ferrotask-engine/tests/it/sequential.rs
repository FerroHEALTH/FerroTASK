// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The iterations of a sequential repeat (PROC 2.0.0 draft, `REPEAT_SPEC`,
//! "Iterations"): the next iteration's gate by period and by schedule,
//! each overrun slot recorded as `slot_skipped`, and the bounds that end
//! the repeat or defer its next iteration.

#![expect(
    clippy::disallowed_types,
    reason = "the repeated item is built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::arm::{NoAppointments, Slot, Timeline};
use ferrotask_engine::execution::{Act, Caller, Source};
use ferrotask_engine::phase::Place;
use ferrotask_engine::repeat::sequential::{
    self, Bound, Bounds, Ended, Iteration, Next, NextIteration, UntilCondition,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};

fn uid(n: u32) -> HierObjectId {
    HierObjectId::new(format!("6f1d2a3b-0000-4000-8000-{n:012}")).unwrap()
}

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn repeated(repeat: &Value) -> PlanItem {
    let mut spec = repeat.clone();
    spec["_type"] = json!("REPEAT_SPEC");
    spec["parallel"] = json!(false);
    spec["instance_is_focus"] = json!(false);
    serde_json::from_value(json!({
        "_type": "PERFORMABLE_TASK",
        "id": "obs",
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": "obs"},
        "required": true,
        "repeat": spec
    }))
    .unwrap()
}

fn next(item: &PlanItem, last: Iteration, bounds: Bounds) -> Next {
    let timeline = Timeline::new(
        TimeZone::get("Europe/Amsterdam").unwrap(),
        at("2027-01-04T12:00:00Z"),
    );
    let caller = Caller {
        source: Source::Performer,
        actor: PartyProxy::PartySelf(PartySelf { external_ref: None }),
    };
    let when = Iso8601DateTime {
        value: last.end.to_string(),
    };
    let act = Act {
        caller: &caller,
        at: &when,
        reason: None,
    };
    let now = last.end.in_tz("Europe/Amsterdam").unwrap();
    let mut n = 10;
    sequential::next(
        &Ended {
            item,
            task_definitions: &[],
            place: Place {
                plan_execution: &uid(800),
                parent: None,
            },
            last,
            reached: at("2027-01-04T12:00:00Z"),
            bounds,
            timeline: &timeline,
            appointments: &NoAppointments,
            act: &act,
            now: &now,
        },
        &mut || {
            n += 1;
            uid(n)
        },
    )
    .unwrap()
}

const OPEN: Bounds = Bounds {
    until_occurred: false,
    until_condition: UntilCondition::NotSet,
};

fn iteration(next: Next) -> NextIteration {
    match next {
        Next::Iteration(next) => *next,
        other => panic!("no next iteration: {other:?}"),
    }
}

/// The instants of the `slot_skipped` events.
fn skipped(next: &NextIteration) -> Vec<Timestamp> {
    next.events
        .iter()
        .filter_map(|event| match event.event() {
            ExecutionEvent::StructureEvent(event) if event.kind.as_str() == "slot_skipped" => {
                event.instant.as_deref().map(|value| at(&value.value))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn an_overrun_iteration_starts_the_next_at_its_end_and_records_each_slot_it_overran() {
    let item = repeated(
        &json!({"max_count": 5, "period": {"_type": "Iso8601_duration", "value": "PT1H"}}),
    );
    let next = iteration(next(
        &item,
        Iteration {
            number: 1,
            start: at("2027-01-04T12:00:00Z"),
            end: at("2027-01-04T14:30:00Z"),
        },
        OPEN,
    ));
    assert_eq!(
        vec![at("2027-01-04T13:00:00Z"), at("2027-01-04T14:00:00Z")],
        skipped(&next)
    );
    assert_eq!(Slot::EarliestStart, next.wake.1.slot);
    assert_eq!(at("2027-01-04T14:30:00Z"), next.wake.1.due);
    let task = &next.reached.tasks[0];
    assert_eq!((2, Some(2)), (task.execution_number, task.iteration));
}

#[test]
fn an_iteration_that_ends_early_waits_for_its_period_across_the_spring_change() {
    let item = repeated(&json!({"period": {"_type": "Iso8601_duration", "value": "P1D"}}));
    let next = iteration(next(
        &item,
        Iteration {
            number: 1,
            start: at("2027-03-27T11:00:00Z"),
            end: at("2027-03-27T11:20:00Z"),
        },
        OPEN,
    ));
    assert_eq!(Vec::<Timestamp>::new(), skipped(&next));
    assert_eq!(
        at("2027-03-28T10:00:00Z"),
        next.wake.1.due,
        "23 hours later"
    );
}

#[test]
fn a_scheduled_iteration_starts_at_the_first_instant_at_or_after_the_end() {
    let item = repeated(&json!({"schedule": {
        "_type": "DV_PERIODIC_TIME_SPECIFICATION",
        "value": {"_type": "DV_PARSABLE", "value": "[20000101T0000]/(4h)", "formalism": "HL7:PIVL"}
    }}));
    let next = iteration(next(
        &item,
        Iteration {
            number: 1,
            start: at("2027-01-04T15:00:00Z"),
            end: at("2027-01-05T00:30:00Z"),
        },
        OPEN,
    ));
    assert_eq!(
        vec![at("2027-01-04T19:00:00Z"), at("2027-01-04T23:00:00Z")],
        skipped(&next)
    );
    assert_eq!(at("2027-01-05T03:00:00Z"), next.wake.1.due);
}

#[test]
fn the_bounds_end_or_defer_the_repeat() {
    let last = Iteration {
        number: 3,
        start: at("2027-01-04T12:00:00Z"),
        end: at("2027-01-04T12:30:00Z"),
    };
    let item = repeated(
        &json!({"max_count": 3, "period": {"_type": "Iso8601_duration", "value": "PT1H"}}),
    );
    assert_eq!(Next::Ends(Bound::MaxCount), next(&item, last, OPEN));
    let unbounded = repeated(&json!({"period": {"_type": "Iso8601_duration", "value": "PT1H"}}));
    let condition = |value| Bounds {
        until_occurred: false,
        until_condition: value,
    };
    assert_eq!(
        Next::Ends(Bound::Condition),
        next(&unbounded, last, condition(UntilCondition::True))
    );
    assert_eq!(
        Next::Deferred,
        next(&unbounded, last, condition(UntilCondition::Unknown))
    );
    assert!(matches!(
        next(&unbounded, last, condition(UntilCondition::NotTrue)),
        Next::Iteration(_)
    ));
    assert_eq!(
        Next::Ends(Bound::Until),
        next(
            &unbounded,
            last,
            Bounds {
                until_occurred: true,
                until_condition: UntilCondition::NotSet
            }
        )
    );
}

#[test]
fn a_timer_until_before_the_next_start_ends_the_repeat() {
    let item = repeated(&json!({
        "period": {"_type": "Iso8601_duration", "value": "PT1H"},
        "until": {"_type": "DURATION_EVENT", "duration": {"_type": "Iso8601_duration", "value": "PT1H"}}
    }));
    let last = Iteration {
        number: 1,
        start: at("2027-01-04T12:00:00Z"),
        end: at("2027-01-04T12:30:00Z"),
    };
    assert_eq!(Next::Ends(Bound::Until), next(&item, last, OPEN));
}
