// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executions list and an execution's page lead with what needs
//! attention (docs/architecture.md section 12): the list's views with their
//! counts, the execution's banner, its history and its records, collapsed,
//! and no member section 12 keeps out on either page.

use ferrotask_operator_api::execution::{
    ExecutionCounts, ExecutionPage, ExecutionSummary, Hold, Proposal, TERMINAL, WorkPlanExecution,
};
use ferrotask_operator_api::paths::OPERATOR;
use http::StatusCode;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::instances::{EXECUTION, counts, execution, history, mount_counts, mount_reads, summary};
use crate::support::{Console, FIRST_TOKEN, problem};

/// The uid of the synthetic execution's one item execution.
const ITEM: &str = "5b0e1c7a-0000-4000-8000-00000000c001";

/// An invented value every excluded member carries, which no page may show.
const VALUE: &str = "synthetic-excluded-value-7";

/// The members of an execution's records section 12 keeps out.
const EXCLUDED: [&str; 12] = [
    "subject",
    "ehr_id",
    "encounter",
    "based_on",
    "focus",
    "owner",
    "performer",
    "business_status",
    "entries",
    "reported_entries",
    "decision_result",
    "context_values",
];

/// The members of a proposal section 12 keeps out.
const EXCLUDED_OF_A_PROPOSAL: [&str; 7] = [
    "source",
    "branch_id",
    "priority",
    "arguments",
    "basis",
    "results",
    "decided_by",
];

/// The page `address` drawn for the operator, its status and its body.
async fn drawn(console: &Console, address: &str) -> (StatusCode, String) {
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get(address, &cookie).await;
    (response.status(), body)
}

/// Mounts `answer` as the operator API's read of the synthetic execution,
/// ahead of any other.
async fn mount_execution(console: &Console, answer: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution/{EXECUTION}")))
        .respond_with(answer)
        .with_priority(1)
        .mount(&console.ferrotask)
        .await;
}

/// The answer that serves `body` as JSON.
fn serving(body: &impl serde::Serialize) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_string(serde_json::to_string(body).expect("the fixture serializes"))
}

/// The synthetic execution's page with the execution `execution`.
async fn execution_page(execution: &WorkPlanExecution) -> String {
    let console = Console::start().await;
    mount_reads(&console).await;
    mount_execution(&console, serving(execution)).await;
    let (status, body) = drawn(&console, &format!("/instances/{EXECUTION}")).await;
    assert_eq!(StatusCode::OK, status);
    body
}

/// The synthetic execution with one pending proposal and one open hold on
/// its item.
fn with_proposal_and_hold() -> WorkPlanExecution {
    let mut run = execution();
    run.proposals = vec![Proposal {
        uid: String::from("synthetic-proposal-uid-1"),
        work_plan_execution: String::from(EXECUTION),
        target: String::from(ITEM),
        kind: String::from("enable"),
        transition: Some(String::from("enable")),
        state: String::from("pending"),
        created_time: String::from("2026-12-01T09:05:00Z"),
        decided_time: None,
    }];
    run.holds = vec![Hold {
        uid: String::from("synthetic-hold-uid-1"),
        work_plan_execution: String::from(EXECUTION),
        task_execution: String::from(ITEM),
        cause: String::from("scope_exit"),
        outcome: String::from("cancel"),
        hold_until: None,
        state: String::from("open"),
        created_time: String::from("2026-12-01T09:06:00Z"),
        ended_time: None,
    }];
    run
}

#[tokio::test]
async fn the_listing_opens_on_what_needs_attention() {
    let console = Console::start().await;
    mount_reads(&console).await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution")))
        .and(query_param("attention", "true"))
        .respond_with(serving(&page(vec![summary()])))
        .with_priority(1)
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let (status, body) = drawn(&console, "/").await;
    assert_eq!(StatusCode::OK, status);
    assert!(
        body.contains("aria-current=\"page\" data-tab=\"attention\""),
        "the attention view is the current tab"
    );
    assert!(body.contains(EXECUTION), "the execution is listed");
}

#[tokio::test]
async fn each_tab_carries_its_count() {
    let console = Console::start().await;
    mount_reads(&console).await;
    let (status, body) = drawn(&console, "/").await;
    assert_eq!(StatusCode::OK, status);
    for words in [
        "3 need attention",
        "5 active",
        "2 ended since 2026-12-01T00:00:00Z",
    ] {
        assert!(body.contains(words), "a tab counts {words}");
    }
    for view in ["attention", "active", "ended", "all"] {
        assert!(
            body.contains(&format!("href=\"/?view={view}\"")),
            "the {view} view has its tab"
        );
    }
}

#[tokio::test]
async fn the_active_view_asks_for_the_active_executions() {
    let console = Console::start().await;
    mount_reads(&console).await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution")))
        .and(query_param("status", "active"))
        .respond_with(serving(&page(Vec::new())))
        .with_priority(1)
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let (status, body) = drawn(&console, "/?view=active").await;
    assert_eq!(StatusCode::OK, status);
    assert!(body.contains("No execution is active."));
}

#[tokio::test]
async fn the_ended_view_asks_for_every_terminal_status() {
    let console = Console::start().await;
    mount_reads(&console).await;
    let mut ended = Mock::given(method("GET")).and(path(format!("{OPERATOR}/work_plan_execution")));
    for status in TERMINAL {
        ended = ended.and(query_param("status", status));
    }
    ended
        .respond_with(serving(&page(Vec::new())))
        .with_priority(1)
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let (status, body) = drawn(&console, "/?view=ended").await;
    assert_eq!(StatusCode::OK, status);
    assert!(body.contains("No execution has ended."));
    assert!(body.contains("the list holds every ended execution"));
}

#[tokio::test]
async fn the_view_of_every_execution_offers_the_status_filter() {
    let console = Console::start().await;
    mount_reads(&console).await;
    let (status, body) = drawn(&console, "/?view=all").await;
    assert_eq!(StatusCode::OK, status);
    assert!(body.contains("name=\"status\""), "the filter is drawn");
    let (_, attention) = drawn(&console, "/").await;
    assert!(
        !attention.contains("<select id=\"status\""),
        "the attention view has no status filter"
    );
}

#[tokio::test]
async fn a_refused_count_refuses_the_listing() {
    let console = Console::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/execution_count")))
        .respond_with(problem(503, &[]))
        .mount(&console.ferrotask)
        .await;
    mount_reads(&console).await;
    let (status, body) = drawn(&console, "/").await;
    assert_eq!(StatusCode::BAD_GATEWAY, status);
    assert!(!body.contains(EXECUTION), "no execution is listed");
}

#[tokio::test]
async fn a_count_below_zero_refuses_the_listing() {
    let console = Console::start().await;
    mount_counts(
        &console,
        &ExecutionCounts {
            attention: -1,
            ..counts()
        },
    )
    .await;
    mount_reads(&console).await;
    let (status, body) = drawn(&console, "/").await;
    assert_eq!(StatusCode::BAD_GATEWAY, status);
    assert!(!body.contains(EXECUTION), "no execution is listed");
}

#[tokio::test]
async fn an_overdue_item_opens_the_page_with_a_warning_banner() {
    let mut run = execution();
    run.items[0].due_time = Some(String::from("2026-12-01T09:30:00Z"));
    let body = execution_page(&run).await;
    assert!(body.contains("id=\"attention\" class=\"fui-notice fui-tone-warn\""));
    assert!(
        body.contains(
            "synthetic_task, execution 1, is open past its due time 2026-12-01T09:30:00Z."
        )
    );
}

#[tokio::test]
async fn a_failed_item_no_retry_answers_opens_the_page_with_a_fault_banner() {
    let mut run = execution();
    run.items[0].state = String::from("failed");
    let body = execution_page(&run).await;
    assert!(body.contains("id=\"attention\" class=\"fui-notice fui-tone-bad\""));
    assert!(body.contains("synthetic_task, execution 1, failed and no retry answers it."));
}

#[tokio::test]
async fn a_failed_execution_opens_the_page_with_a_fault_banner() {
    let mut run = execution();
    run.status = String::from("failed");
    let body = execution_page(&run).await;
    assert!(body.contains("The execution failed."));
}

#[tokio::test]
async fn an_execution_with_nothing_overdue_or_failed_has_no_banner() {
    let body = execution_page(&execution()).await;
    assert!(!body.contains("id=\"attention\""), "no banner is drawn");
}

#[tokio::test]
async fn records_that_do_not_read_say_so_in_the_banner() {
    let mut run = execution();
    run.items[0].state = String::from("synthetic_state");
    let body = execution_page(&run).await;
    assert!(body.contains("What needs attention cannot be told"));
}

#[tokio::test]
async fn the_page_shows_the_first_events_and_links_the_whole_history() {
    let console = Console::start().await;
    mount_reads(&console).await;
    Mock::given(method("GET"))
        .and(path(format!(
            "{OPERATOR}/work_plan_execution/{EXECUTION}/history"
        )))
        .and(query_param("offset", "0"))
        .and(query_param("fetch", "10"))
        .respond_with(serving(&history()))
        .with_priority(1)
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let (status, body) = drawn(&console, &format!("/instances/{EXECUTION}")).await;
    assert_eq!(StatusCode::OK, status);
    assert!(body.contains("synthetic_verb"), "the event's verb is drawn");
    assert!(body.contains("system"), "the event's source kind is drawn");
    assert!(body.contains(&format!("href=\"/instances/{EXECUTION}/history\"")));
}

#[tokio::test]
async fn a_refused_history_read_draws_a_notice_and_the_rest() {
    let console = Console::start().await;
    mount_reads(&console).await;
    Mock::given(method("GET"))
        .and(path(format!(
            "{OPERATOR}/work_plan_execution/{EXECUTION}/history"
        )))
        .respond_with(problem(503, &[]))
        .with_priority(1)
        .mount(&console.ferrotask)
        .await;
    let (status, body) = drawn(&console, &format!("/instances/{EXECUTION}")).await;
    assert_eq!(StatusCode::OK, status);
    assert!(body.contains("The history could not be read."));
    assert!(body.contains("Execution records"), "the records are drawn");
}

#[tokio::test]
async fn the_records_start_collapsed() {
    let body = execution_page(&execution()).await;
    assert!(
        body.contains("<details class=\"fui-disclosure\"><summary>Execution records</summary>"),
        "the records sit in a closed disclosure"
    );
}

#[tokio::test]
async fn a_proposal_and_a_hold_are_drawn_by_their_target_never_their_own_uid() {
    let body = execution_page(&with_proposal_and_hold()).await;
    for drawn in ["enable", "pending", "scope_exit", "cancel", "open"] {
        assert!(body.contains(drawn), "{drawn} is drawn");
    }
    for hidden in ["synthetic-proposal-uid-1", "synthetic-hold-uid-1"] {
        assert!(!body.contains(hidden), "{hidden} is not drawn");
    }
}

// NOTE: EHDS Regulation (EU) 2025/327 Annex II §3.2 logs every access event, and the server
// logs each read of an execution, so every view reads it afresh.
#[tokio::test]
async fn every_view_reads_the_execution_from_the_operator_api() {
    let console = Console::start().await;
    mount_reads(&console).await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution/{EXECUTION}")))
        .respond_with(serving(&execution()))
        .with_priority(1)
        .expect(2)
        .mount(&console.ferrotask)
        .await;
    for _ in 0..2 {
        let (status, _) = drawn(&console, &format!("/instances/{EXECUTION}")).await;
        assert_eq!(StatusCode::OK, status);
    }
}

#[tokio::test]
async fn a_view_whose_access_record_fails_shows_no_record() {
    let console = Console::start().await;
    mount_reads(&console).await;
    mount_execution(&console, problem(503, &[])).await;
    let (status, body) = drawn(&console, &format!("/instances/{EXECUTION}")).await;
    assert_eq!(StatusCode::BAD_GATEWAY, status);
    assert!(!body.contains("synthetic_task"), "no record is drawn");
}

/// A listing page of `executions`, the last.
fn page(executions: Vec<ExecutionSummary>) -> ExecutionPage {
    ExecutionPage {
        executions,
        continuation: None,
    }
}

/// `document` with `member` set to the invented value in the object at
/// `place`, a JSON pointer.
#[expect(
    clippy::disallowed_types,
    reason = "the wire seam: a member no operator API type defines is added to the document served"
)]
fn carrying(document: &impl serde::Serialize, place: &str, member: &str) -> serde_json::Value {
    let mut value = serde_json::to_value(document).expect("the fixture serializes");
    value
        .pointer_mut(place)
        .and_then(serde_json::Value::as_object_mut)
        .expect("the place is an object")
        .insert(member.to_owned(), serde_json::Value::from(VALUE));
    value
}

#[tokio::test]
async fn no_excluded_member_reaches_the_listing() {
    for member in EXCLUDED {
        let console = Console::start().await;
        mount_reads(&console).await;
        Mock::given(method("GET"))
            .and(path(format!("{OPERATOR}/work_plan_execution")))
            .respond_with(serving(&carrying(
                &page(vec![summary()]),
                "/executions/0",
                member,
            )))
            .with_priority(1)
            .mount(&console.ferrotask)
            .await;
        let (status, body) = drawn(&console, "/").await;
        assert_eq!(StatusCode::BAD_GATEWAY, status, "{member} is refused");
        assert!(!body.contains(VALUE), "{member} is not drawn");
    }
}

#[tokio::test]
async fn no_excluded_member_reaches_the_execution_page() {
    let record = with_proposal_and_hold();
    let places = EXCLUDED
        .iter()
        .flat_map(|member| ["", "/plans/0", "/items/0", "/holds/0"].map(|place| (place, *member)))
        .chain(
            EXCLUDED
                .iter()
                .chain(EXCLUDED_OF_A_PROPOSAL.iter())
                .map(|member| ("/proposals/0", *member)),
        );
    for (place, member) in places {
        let console = Console::start().await;
        mount_reads(&console).await;
        mount_execution(&console, serving(&carrying(&record, place, member))).await;
        let (status, body) = drawn(&console, &format!("/instances/{EXECUTION}")).await;
        assert_eq!(
            StatusCode::BAD_GATEWAY,
            status,
            "{member} at {place:?} is refused"
        );
        assert!(!body.contains(VALUE), "{member} at {place:?} is not drawn");
    }
}
