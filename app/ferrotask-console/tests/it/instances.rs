// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The instance pages: the listing, one execution and its history, read
//! from the operator API with the operator's own token.

use ferrotask_operator_api::execution::{
    ExecutionCounts, ExecutionPage, ExecutionSummary, ItemExecution, ItemKind, TaskPlanExecution,
    WorkPlanExecution,
};
use ferrotask_operator_api::history::{EventClass, HistoryEvent, HistoryPage};
use ferrotask_operator_api::paths::OPERATOR;
use http::StatusCode;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Console, FIRST_TOKEN, bearer};

/// The uid of the synthetic execution every case reads.
pub(crate) const EXECUTION: &str = "5b0e1c7a-0000-4000-8000-00000000a001";

/// A summary of the synthetic execution.
pub(crate) fn summary() -> ExecutionSummary {
    ExecutionSummary {
        uid: String::from(EXECUTION),
        definition: String::from("synthetic.work_plan.v1"),
        status: String::from("active"),
        created_time: String::from("2026-12-01T09:00:00Z"),
    }
}

/// The synthetic execution with one plan and one task.
pub(crate) fn execution() -> WorkPlanExecution {
    WorkPlanExecution {
        uid: String::from(EXECUTION),
        definition: String::from("synthetic.work_plan.v1"),
        replaces: None,
        replaced_by: None,
        status: String::from("active"),
        created_time: String::from("2026-12-01T09:00:00Z"),
        activation_time: Some(String::from("2026-12-01T09:00:01Z")),
        timeline_origin: None,
        termination_time: None,
        plans: vec![TaskPlanExecution {
            uid: String::from("5b0e1c7a-0000-4000-8000-00000000b001"),
            work_plan_execution: String::from(EXECUTION),
            plan_id: String::from("synthetic_plan"),
            execution_number: 1,
            started_by: None,
            status: String::from("active"),
            start_time: Some(String::from("2026-12-01T09:00:01Z")),
            end_time: None,
        }],
        items: vec![ItemExecution {
            kind: ItemKind::TaskExecution,
            uid: String::from("5b0e1c7a-0000-4000-8000-00000000c001"),
            plan_execution: String::from("5b0e1c7a-0000-4000-8000-00000000b001"),
            item_id: String::from("synthetic_task"),
            execution_number: 1,
            iteration: None,
            parent: None,
            retry_of: None,
            started_execution: None,
            state: String::from("available"),
            available_time: Some(String::from("2026-12-01T09:00:02Z")),
            earliest_start: None,
            due_time: None,
            start_time: None,
            end_time: None,
            priority: None,
            chosen_branch: None,
            added_items: Vec::new(),
        }],
        proposals: Vec::new(),
        holds: Vec::new(),
    }
}

/// The synthetic execution's history: one live event and one erased.
pub(crate) fn history() -> HistoryPage {
    HistoryPage {
        events: vec![
            HistoryEvent {
                sequence: 1,
                class: EventClass::TaskTransitionEvent,
                verb: Some(String::from("synthetic_verb")),
                time: Some(String::from("2026-12-01T09:00:02Z")),
                target: Some(String::from("synthetic_task")),
                state: Some(String::from("available")),
                source: Some(String::from("system")),
                erased: false,
            },
            HistoryEvent {
                sequence: 2,
                class: EventClass::RecordEvent,
                verb: None,
                time: None,
                target: None,
                state: None,
                source: None,
                erased: true,
            },
        ],
    }
}

/// The counts the operator API answers: three that need attention, five
/// active and two ended today.
pub(crate) fn counts() -> ExecutionCounts {
    ExecutionCounts {
        measured_at: String::from("2026-12-01T10:00:00Z"),
        active: 5,
        attention: 3,
        ended: 2,
        ended_since: String::from("2026-12-01T00:00:00Z"),
    }
}

/// Mounts the operator API's counts of the executions as `counts`.
pub(crate) async fn mount_counts(console: &Console, counts: &ExecutionCounts) {
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/execution_count")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(serde_json::to_string(counts).expect("the fixture serializes")),
        )
        .mount(&console.ferrotask)
        .await;
}

/// Mounts the operator API's counts and its three reads of the synthetic
/// execution.
pub(crate) async fn mount_reads(console: &Console) {
    mount_counts(console, &counts()).await;
    let page = ExecutionPage {
        executions: vec![summary()],
        continuation: None,
    };
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(serde_json::to_string(&page).expect("the fixture serializes")),
        )
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution/{EXECUTION}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(
                serde_json::to_string(&execution()).expect("the fixture serializes"),
            ),
        )
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "{OPERATOR}/work_plan_execution/{EXECUTION}/history"
        )))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(
                serde_json::to_string(&history()).expect("the fixture serializes"),
            ),
        )
        .mount(&console.ferrotask)
        .await;
}

#[tokio::test]
async fn the_listing_draws_each_execution_with_its_status() {
    let console = Console::start().await;
    mount_reads(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains(EXECUTION), "the listing names the execution");
    assert!(body.contains("synthetic.work_plan.v1"));
    assert!(
        body.contains(&format!("/instances/{EXECUTION}")),
        "the row links the execution's page"
    );
}

#[tokio::test]
async fn the_listing_reads_with_the_operators_own_token() {
    let console = Console::start().await;
    mount_counts(&console, &counts()).await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution")))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .and(query_param("status", "failed"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(r#"{"executions":[],"continuation":null}"#),
        )
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post("/", &cookie, &[("status", "failed"), ("page", "1")])
        .await;
    assert_eq!(StatusCode::OK, response.status());
}

#[tokio::test]
async fn an_execution_draws_its_plans_and_items() {
    let console = Console::start().await;
    mount_reads(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .get(&format!("/instances/{EXECUTION}"), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("synthetic_plan"), "the plan is drawn");
    assert!(body.contains("synthetic_task"), "the item is drawn");
    assert!(
        body.contains(&format!("/instances/{EXECUTION}/history")),
        "the page links its history"
    );
}

#[tokio::test]
async fn the_history_draws_an_erased_event_by_its_class_alone() {
    let console = Console::start().await;
    mount_reads(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .get(&format!("/instances/{EXECUTION}/history"), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("synthetic_verb"), "the live event is drawn");
    assert!(body.contains("Erased"), "the erased event is marked");
}

#[tokio::test]
async fn a_visit_with_no_session_leads_to_the_sign_in() {
    let console = Console::start().await;
    let (response, _) = console.get("/", "ferrotask_console=none").await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert!(
        crate::support::header(&response, "location").starts_with("/sign-in"),
        "the visit leads to the sign-in"
    );
}
