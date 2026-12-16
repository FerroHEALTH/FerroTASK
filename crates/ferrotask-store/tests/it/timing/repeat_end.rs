// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! How a repeat ends: by its until condition, and by an exit on a timer.

use super::{
    activated, bounded, fire, first_dose, group_state, moved, states, stop, structure,
    until_stopped,
};
use crate::executor::{EXECUTION, group, task, work_plan};
use crate::support::admitted;
use ferrotask_store::history;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn a_true_until_condition_ends_the_repeat() {
    if !admitted("a_true_until_condition_ends_the_repeat") {
        return;
    }
    let (_owner, application, key, _postgres) = activated(&until_stopped()).await;
    stop(&application, &key, "present", Some(true)).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed"],
        states(&application, &key, "dose").await,
        "an until_condition that is True ends the repeat before a further iteration"
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_false_until_condition_lets_the_next_iteration_start() {
    if !admitted("a_false_until_condition_lets_the_next_iteration_start") {
        return;
    }
    let (_owner, application, key, _postgres) = activated(&until_stopped()).await;
    stop(&application, &key, "present", Some(false)).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed", "available"],
        states(&application, &key, "dose").await,
        "an until_condition that is False lets iteration 2 start at its gate"
    );
}

#[tokio::test]
async fn an_absent_driven_until_condition_lets_the_next_iteration_start() {
    if !admitted("an_absent_driven_until_condition_lets_the_next_iteration_start") {
        return;
    }
    let (_owner, application, key, _postgres) = activated(&until_stopped()).await;
    stop(&application, &key, "absent", None).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed", "available"],
        states(&application, &key, "dose").await,
        "an until_condition over data not recorded counts as not true"
    );
}

#[tokio::test]
async fn an_unknown_until_condition_defers_the_next_iteration() {
    if !admitted("an_unknown_until_condition_defers_the_next_iteration") {
        return;
    }
    let (_owner, application, key, _postgres) = activated(&until_stopped()).await;
    stop(&application, &key, "unknown", None).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed"],
        states(&application, &key, "dose").await,
        "an until_condition that is unknown creates no further iteration while it stays unknown"
    );
    assert!(
        !structure(&application, &key)
            .await
            .iter()
            .any(|kind| kind == "iteration"),
        "a deferred iteration records no creation"
    );
}

#[tokio::test]
async fn an_item_event_until_ends_the_repeat_at_the_end_of_its_open_iteration() {
    if !admitted("an_item_event_until_ends_the_repeat_at_the_end_of_its_open_iteration") {
        return;
    }
    let plan = bounded(
        "until",
        &json!({"_type": "ITEM_EVENT", "item_id": "wean", "states": ["completed"]}),
    );
    let (_owner, application, key, _postgres) = activated(&plan).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed", "available"],
        states(&application, &key, "dose").await,
        "before its until occurs the repeat runs on"
    );
    moved(
        &application,
        &key,
        ("wean", 1),
        ("commence", "underway", "2027-01-04T13:10:00Z"),
    )
    .await;
    moved(
        &application,
        &key,
        ("wean", 1),
        ("finish", "completed", "2027-01-04T13:20:00Z"),
    )
    .await;
    moved(
        &application,
        &key,
        ("dose", 2),
        ("commence", "underway", "2027-01-04T13:30:00Z"),
    )
    .await;
    moved(
        &application,
        &key,
        ("dose", 2),
        ("finish", "completed", "2027-01-04T14:00:00Z"),
    )
    .await;
    assert_eq!(
        vec!["completed", "completed"],
        states(&application, &key, "dose").await,
        "no iteration starts after the ITEM_EVENT until occurred"
    );
    assert_eq!(
        1_i64,
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM occurrence WHERE mark = 'until'")
            .fetch_one(application.pool())
            .await
            .unwrap(),
        "the until is recorded once, in the scope of the iteration open when it occurred"
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_exit_by_timer_cancels_what_was_not_started_and_settles_with_the_underway_work() {
    if !admitted("an_exit_by_timer_cancels_what_was_not_started_and_settles_with_the_underway_work")
    {
        return;
    }
    let mut inner = group("ward", "parallel", &[task("a"), task("b")]);
    inner["exit"] = json!({
        "_type": "EXIT_SPEC",
        "events": [{"_type": "DURATION_EVENT", "duration": {"_type": "Iso8601_duration", "value": "PT2H"}}],
        "interrupting": false,
        "outcome": "cancelled",
        "confirmation": "none"
    });
    let plan = work_plan(&group("body", "parallel", &[inner]));
    let (_owner, application, key, _postgres) = activated(&plan).await;
    let key = Arc::new(key);
    moved(
        &application,
        &key,
        ("b", 1),
        ("commence", "underway", "2027-01-04T12:30:00Z"),
    )
    .await;

    assert_eq!(
        vec!["exit/0".to_owned()],
        fire(&application, &key, "replica", "2027-01-04T14:00:00Z").await
    );
    assert_eq!(vec!["cancelled"], states(&application, &key, "a").await);
    assert_eq!(
        vec!["underway"],
        states(&application, &key, "b").await,
        "a non-interrupting exit leaves underway work to finish"
    );
    assert_ne!(
        "cancelled",
        group_state(&application, &key, "ward").await,
        "the group waits on its underway work"
    );

    moved(
        &application,
        &key,
        ("b", 1),
        ("finish", "completed", "2027-01-04T14:30:00Z"),
    )
    .await;
    assert_eq!("cancelled", group_state(&application, &key, "ward").await);
    assert_eq!(vec!["timer", "exit"], structure(&application, &key).await);
    let waiting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM occurrence WHERE mark LIKE 'exit/%'")
            .fetch_one(application.pool())
            .await
            .unwrap();
    assert_eq!(0, waiting, "a settled exit waits no more");
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}
