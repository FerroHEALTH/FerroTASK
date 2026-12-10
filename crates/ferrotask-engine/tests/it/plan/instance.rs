// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Materialisation, activation and window advance of a plan instance (TP
//! §8.1.1, §8.1.2; `docs/architecture.md` section 7.2).

use std::collections::BTreeSet;

use ferrotask_engine::gdl2::program::ContentHash;
use ferrotask_engine::plan::instance::{
    DeploymentTerms, PlanError, PlanInstance, TimerKind, TimerOwner,
};
use ferrotask_engine::plan::timeline::CustomaryTimes;
use ferrotask_engine::plan::window::WindowLength;
use ferrotask_tp::materialised::ItemPath;
use jiff::{SignedDuration, Timestamp};
use openehr_proc::v1_7::task_planning::definition::work_plan::WorkPlan;
use serde_json::from_str;

use super::{amsterdam, duration};

fn text(value: &str) -> String {
    format!(r#"{{"_type": "DV_TEXT", "value": "{value}"}}"#)
}

/// A performable task with the extra members `fields`.
fn task(node: &str, fields: &str) -> String {
    let separator = if fields.is_empty() { "" } else { ", " };
    format!(
        r#"{{"_type": "PERFORMABLE_TASK", "name": {}, "archetype_node_id": "{node}", "description": {},
        "action": {{"_type": "DEFINED_ACTION", "name": {}, "archetype_node_id": "at0900"}}{separator}{fields}}}"#,
        text("task"),
        text("a task"),
        text("act"),
    )
}

/// A `wait_spec` member waiting on one `TIMELINE_MOMENT`.
fn moment_wait(offset: &str, origin: Option<i32>) -> String {
    let origin = origin.map_or(String::new(), |origin| {
        format!(r#", "timeline_origin": {origin}"#)
    });
    format!(
        r#""wait_spec": {{"_type": "TASK_WAIT", "events": [{{"_type": "TIMELINE_MOMENT", "name": {},
        "archetype_node_id": "at0800", "timeline_offset": {}{origin}}}]}}"#,
        text("moment"),
        duration(offset),
    )
}

/// A task group of `members` with the extra members `fields`.
fn group(node: &str, members: &[String], fields: &str) -> String {
    let separator = if fields.is_empty() { "" } else { ", " };
    format!(
        r#"{{"_type": "TASK_GROUP", "name": {}, "archetype_node_id": "{node}", "description": {},
        "members": [{}]{separator}{fields}}}"#,
        text("group"),
        text("a group"),
        members.join(", "),
    )
}

/// A `repeat_spec` member: one or more iterations, `period` apart.
fn unbounded_every(period: &str) -> String {
    format!(
        r#""repeat_spec": {{"_type": "TASK_REPEAT", "repeats": {{"_type": "Proper_interval", "lower": 1,
        "lower_included": true, "upper_included": false, "lower_unbounded": false,
        "upper_unbounded": true}}, "period": {}}}"#,
        duration(period),
    )
}

fn work_plan(definition: &str) -> WorkPlan {
    from_str(&format!(
        r#"{{"_type": "WORK_PLAN", "name": {}, "archetype_node_id": "openEHR-EHR-WORK_PLAN.test.v0",
        "original_language": {{"_type": "CODE_PHRASE",
            "terminology_id": {{"_type": "TERMINOLOGY_ID", "value": "ISO_639-1"}}, "code_string": "en"}},
        "plans": [], "calendar": {{"_type": "PLAN_CALENDAR"}}, "timeline": {{"_type": "PLAN_TIMELINE"}},
        "top_level_plans": [{{"_type": "TASK_PLAN", "name": {}, "archetype_node_id": "openEHR-EHR-TASK_PLAN.test.v0",
            "description": {}, "definition": {definition}}}]}}"#,
        text("plan"),
        text("task plan"),
        text("a task plan"),
    ))
    .unwrap()
}

fn terms() -> DeploymentTerms {
    DeploymentTerms {
        window: WindowLength::default(),
        zone: amsterdam(),
        customary: CustomaryTimes::default(),
        global_timeout: SignedDuration::from_hours(24 * 30),
    }
}

fn instant(at: &str) -> Timestamp {
    at.parse().unwrap()
}

fn hash() -> ContentHash {
    ContentHash::of(b"the canonical bytes of the work plan")
}

fn after(at: Timestamp, hours: i64) -> Timestamp {
    at.checked_add(SignedDuration::from_hours(hours)).unwrap()
}

#[test]
fn an_instance_keeps_its_artefact_hash_for_its_life() {
    let definition = group("at0001", &[task("at0002", "")], "");
    let start = instant("2026-06-01T08:00:00Z");
    let mut instance =
        PlanInstance::materialise(hash(), work_plan(&definition), &terms(), start).unwrap();
    assert_eq!(&hash(), instance.artefact(), "after materialisation");
    instance.activate(&terms(), start).unwrap();
    assert_eq!(&hash(), instance.artefact(), "after activation");
    for day in 1..=10 {
        instance.advance(&terms(), after(start, 12 * day)).unwrap();
    }
    assert_eq!(&hash(), instance.artefact(), "after ten window advances");
}

#[test]
fn materialisation_unrolls_a_repeat_up_to_the_end_of_the_first_window() {
    let section = group("at0001", &[task("at0002", "")], &unbounded_every("PT4H"));
    let definition = group("at0000", &[section], "");
    let instance = PlanInstance::materialise(
        hash(),
        work_plan(&definition),
        &terms(),
        instant("2026-06-01T08:00:00Z"),
    )
    .unwrap();
    assert_eq!(
        3,
        instance
            .plan()
            .repeats()
            .unrolled(&ItemPath::task_plan(0).member(0)),
        "08:00, 12:00 and 16:00 open in a twelve-hour window"
    );
    assert!(
        instance.activation().is_none(),
        "materialisation does not activate"
    );
}

#[test]
fn activation_places_every_moment_and_writes_only_the_timers_inside_the_window() {
    let definition = group(
        "at0001",
        &[
            task("at0002", &moment_wait("PT2H", None)),
            task("at0003", &moment_wait("PT20H", None)),
        ],
        "",
    );
    let start = instant("2026-06-01T08:00:00Z");
    let mut instance =
        PlanInstance::materialise(hash(), work_plan(&definition), &terms(), start).unwrap();
    let timers = instance.activate(&terms(), start).unwrap();
    let mut due: Vec<_> = timers.iter().map(|t| (t.kind, t.due)).collect();
    due.sort();
    assert_eq!(
        vec![
            (TimerKind::TimelineMoment, after(start, 2)),
            (TimerKind::GlobalTimeout, after(start, 24 * 30)),
        ],
        due,
        "the two-hour moment and the global timeout; the twenty-hour moment is past the window"
    );
    let moment = timers
        .iter()
        .find(|t| t.kind == TimerKind::TimelineMoment)
        .unwrap();
    assert_eq!(
        TimerOwner::Item(ItemPath::task_plan(0).member(0)),
        moment.owner,
        "the moment belongs to the task whose wait holds it"
    );
    let later = instance.advance(&terms(), after(start, 12)).unwrap();
    assert_eq!(
        vec![(TimerKind::TimelineMoment, after(start, 20))],
        later.iter().map(|t| (t.kind, t.due)).collect::<Vec<_>>(),
        "the window advance reaches the twenty-hour moment"
    );
    assert!(
        instance
            .advance(&terms(), after(start, 24))
            .unwrap()
            .is_empty(),
        "no timer comes into reach twice"
    );
}

#[test]
fn activation_twice_and_an_advance_before_activation_are_refused() {
    let definition = group("at0001", &[task("at0002", "")], "");
    let start = instant("2026-06-01T08:00:00Z");
    let mut instance =
        PlanInstance::materialise(hash(), work_plan(&definition), &terms(), start).unwrap();
    assert!(
        matches!(instance.advance(&terms(), start), Err(PlanError::NotActive)),
        "no window moves before activation"
    );
    instance.activate(&terms(), start).unwrap();
    assert!(
        matches!(
            instance.activate(&terms(), start),
            Err(PlanError::AlreadyActive)
        ),
        "an active instance is not activated again"
    );
    assert!(
        matches!(
            instance.advance(&terms(), after(start, -1)),
            Err(PlanError::WindowBack)
        ),
        "the window never moves back"
    );
}

#[test]
fn a_moment_counted_from_its_iteration_is_placed_once_per_iteration() {
    let section = group(
        "at0001",
        &[task("at0002", &moment_wait("PT1H", Some(2)))],
        &unbounded_every("PT6H"),
    );
    let definition = group("at0000", &[section], "");
    let start = instant("2026-06-01T08:00:00Z");
    let mut instance =
        PlanInstance::materialise(hash(), work_plan(&definition), &terms(), start).unwrap();
    let mut due: Vec<_> = instance
        .activate(&terms(), start)
        .unwrap()
        .into_iter()
        .filter(|t| t.kind == TimerKind::TimelineMoment)
        .map(|t| t.due)
        .collect();
    assert_eq!(
        vec![after(start, 1), after(start, 7)],
        due,
        "an hour into each of the two iterations the window reaches"
    );
    due = instance
        .advance(&terms(), after(start, 12))
        .unwrap()
        .into_iter()
        .map(|t| t.due)
        .collect();
    assert_eq!(
        vec![after(start, 13), after(start, 19)],
        due,
        "the next window's two iterations"
    );
}

/// Q14: a plan repeating every three months for life stays bounded as the
/// window moves through twenty years in twelve-hour steps.
#[test]
fn window_advance_keeps_an_unbounded_repeating_plan_bounded() {
    let section = group(
        "at0001",
        &[task("at0002", &moment_wait("P7D", Some(2)))],
        &unbounded_every("P3M"),
    );
    let definition = group("at0000", &[section], "");
    let terms = DeploymentTerms {
        global_timeout: SignedDuration::from_hours(24 * 366 * 30),
        ..terms()
    };
    let start = instant("2026-01-15T09:00:00+01:00");
    let section_path = ItemPath::task_plan(0).member(0);
    let mut instance =
        PlanInstance::materialise(hash(), work_plan(&definition), &terms, start).unwrap();
    let mut keys = BTreeSet::new();
    for timer in instance.activate(&terms, start).unwrap() {
        assert!(keys.insert(timer.key), "each timer once");
    }
    let steps = 2 * 365 * 20;
    for step in 1..=steps {
        let at = after(start, 12 * step);
        for timer in instance.advance(&terms, at).unwrap() {
            assert!(
                keys.insert(timer.key.clone()),
                "each timer once: {}",
                timer.key
            );
        }
        let window_end = instance.activation().unwrap().window().end();
        let unrolled = instance.plan().repeats().unrolled(&section_path);
        let started = (0..1000)
            .take_while(|&n| {
                let months = 3 * n;
                let start_n = start
                    .to_zoned_datetime(amsterdam())
                    .checked_add(jiff::Span::new().months(months))
                    .unwrap()
                    .timestamp();
                start_n < window_end
            })
            .count();
        assert_eq!(
            started,
            usize::try_from(unrolled).unwrap(),
            "only the iterations the window has reached are unrolled"
        );
    }
    let iterations = instance.plan().repeats().unrolled(&section_path);
    assert_eq!(80, iterations, "four a year for twenty years");
    assert_eq!(
        usize::try_from(iterations).unwrap() + 1,
        keys.len(),
        "one moment per iteration reached, and the global timeout"
    );
}

#[test]
fn a_periodic_section_with_no_known_entry_unrolls_one_iteration_ahead() {
    let first = task("at0001", "");
    let section = group("at0002", &[task("at0003", "")], &unbounded_every("PT1H"));
    let definition = group("at0000", &[first, section], "");
    let instance = PlanInstance::materialise(
        hash(),
        work_plan(&definition),
        &terms(),
        instant("2026-06-01T08:00:00Z"),
    )
    .unwrap();
    assert_eq!(
        1,
        instance
            .plan()
            .repeats()
            .unrolled(&ItemPath::task_plan(0).member(1)),
        "the section starts when the task before it ends, an instant no window places"
    );
}

#[test]
fn a_calendar_event_is_read_in_the_deployment_zone() {
    let calendar = format!(
        r#""wait_spec": {{"_type": "TASK_WAIT", "events": [{{"_type": "CALENDAR_EVENT", "name": {},
        "archetype_node_id": "at0700", "time": {{"_type": "Iso8601_date_time", "value": "2026-06-01T14:00:00"}}}}]}}"#,
        text("clinic"),
    );
    let definition = group("at0000", &[task("at0001", &calendar)], "");
    let start = instant("2026-06-01T08:00:00Z");
    let mut instance =
        PlanInstance::materialise(hash(), work_plan(&definition), &terms(), start).unwrap();
    let calendar: Vec<_> = instance
        .activate(&terms(), start)
        .unwrap()
        .into_iter()
        .filter(|t| t.kind == TimerKind::CalendarEvent)
        .map(|t| t.due)
        .collect();
    assert_eq!(
        vec![instant("2026-06-01T14:00:00+02:00")],
        calendar,
        "14:00 local summer time"
    );
}
