// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! How far a `TASK_REPEAT` section is unrolled (TP §6.2.2.2, §8.1.1).

use ferrotask_engine::plan::repeat::{RepeatError, RepeatSchedule};
use ferrotask_engine::plan::window::{RuntimeWindow, WindowLength};
use jiff::Timestamp;
use openehr_proc::v1_7::task_planning::definition::task_repeat::TaskRepeat;
use serde_json::{Value, json};

use super::amsterdam;

fn schedule(repeat: &Value) -> Result<RepeatSchedule, RepeatError> {
    let mut object = json!({"_type": "TASK_REPEAT"});
    for (key, value) in repeat.as_object().unwrap() {
        object[key] = value.clone();
    }
    let repeat: TaskRepeat = serde_json::from_value(object).unwrap();
    RepeatSchedule::try_from(&repeat)
}

fn repeats(lower: i32, upper: Option<i32>) -> Value {
    match upper {
        Some(upper) => json!({
            "_type": "Proper_interval", "lower": lower, "upper": upper,
            "lower_included": true, "upper_included": true,
            "lower_unbounded": false, "upper_unbounded": false
        }),
        None => json!({
            "_type": "Proper_interval", "lower": lower,
            "lower_included": true, "upper_included": false,
            "lower_unbounded": false, "upper_unbounded": true
        }),
    }
}

fn instant(at: &str) -> Timestamp {
    at.parse().unwrap()
}

fn window(start: &str) -> RuntimeWindow {
    RuntimeWindow::opening_at(instant(start), WindowLength::default()).unwrap()
}

#[test]
fn the_repeats_interval_bounds_the_iterations() {
    let bounded = schedule(&json!({"repeats": repeats(2, Some(5))})).unwrap();
    assert_eq!((2, Some(5)), (bounded.least(), bounded.most()), "two to five");
    let open = schedule(&json!({"repeats": repeats(1, None)})).unwrap();
    assert_eq!((1, None), (open.least(), open.most()), "one or more");
    assert_eq!(
        Some(RepeatError::Inverted { least: 5, most: 2 }),
        schedule(&json!({"repeats": {
            "_type": "Proper_interval", "lower": 5, "upper": 2,
            "lower_included": true, "upper_included": true,
            "lower_unbounded": false, "upper_unbounded": false
        }})).err(),
        "at least five and at most two is refused"
    );
}

#[test]
fn a_period_unrolls_every_iteration_the_window_reaches() {
    let every_four_hours =
        schedule(&json!({"repeats": repeats(1, None), "period": super::duration("PT4H")})).unwrap();
    let entry = instant("2026-06-01T08:00:00Z");
    assert_eq!(
        Ok(3),
        every_four_hours.unrolled_through(entry, &amsterdam(), &window("2026-06-01T08:00:00Z"), 0),
        "08:00, 12:00 and 16:00 lie in a twelve-hour window; 20:00 is its end"
    );
}

#[test]
fn the_most_iterations_cap_the_unrolling() {
    let twice = schedule(&json!({"repeats": repeats(1, Some(2)), "period": super::duration("PT1H")})).unwrap();
    assert_eq!(
        Ok(2),
        twice.unrolled_through(
            instant("2026-06-01T08:00:00Z"),
            &amsterdam(),
            &window("2026-06-01T08:00:00Z"),
            0
        ),
        "two at most, though twelve fit"
    );
}

#[test]
fn a_section_with_no_period_unrolls_one_iteration_ahead() {
    let open = schedule(&json!({"repeats": repeats(3, None)})).unwrap();
    let entry = instant("2026-06-01T08:00:00Z");
    let window = window("2026-06-01T08:00:00Z");
    assert_eq!(
        Ok(1),
        open.unrolled_through(entry, &amsterdam(), &window, 0),
        "its next start is when the iteration before it ends"
    );
    assert_eq!(
        Ok(2),
        open.unrolled_through(entry, &amsterdam(), &window, 2),
        "a window never takes an iteration back"
    );
}

#[test]
fn a_monthly_period_keeps_its_day_of_the_month() {
    let monthly = schedule(&json!({"repeats": repeats(1, None), "period": super::duration("P3M")})).unwrap();
    let entry = instant("2026-01-15T09:00:00+01:00");
    assert_eq!(
        Ok(Some(instant("2026-07-15T09:00:00+02:00"))),
        monthly.start_of(2, entry, &amsterdam()),
        "the third iteration is six months on, at the same local time"
    );
}

#[test]
fn a_zero_or_negative_period_is_refused() {
    assert_eq!(
        Some(RepeatError::ZeroPeriod),
        schedule(&json!({"period": super::duration("PT0S")})).err(),
        "a zero period spaces nothing"
    );
    assert!(
        matches!(schedule(&json!({"period": super::duration("-PT1H")})), Err(RepeatError::Period(_))),
        "a negative period is refused"
    );
}
