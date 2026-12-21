// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Overview over a `wiremock` FerroTASK server: the operator's own token
//! goes to the operator API, each read stands alone, and a refused or
//! unreachable read is drawn as its failure.

use laravel::testing::MakesHttpRequests as _;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{ACCESS, Console, SESSION_COOKIE, fixture};

#[tokio::test]
async fn the_overview_reads_the_operator_api_with_the_operators_token() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path("/ferrotask/operator/v1/execution_count"))
        .and(header("authorization", format!("Bearer {ACCESS}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("execution-count.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    console.serve_fixtures().await.expect("the fixtures mount");
    let page = console.app.get("/").cookie(SESSION_COOKIE, &session).await;
    page.assert_ok();
    page.assert_inertia()
        .component("Overview")
        .equals("overview.counts.state", "read")
        .equals("overview.counts.value.active", 1284)
        .equals("overview.counts.value.attention", 3);
}

#[tokio::test]
async fn the_overview_asks_for_the_oldest_executions_that_need_attention() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path("/ferrotask/operator/v1/work_plan_execution"))
        .and(query_param("attention", "true"))
        .and(query_param("sort", "created"))
        .and(query_param("order", "asc"))
        .and(query_param("fetch", "5"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("executions-attention.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    console.serve_fixtures().await.expect("the fixtures mount");
    let page = console.app.get("/").cookie(SESSION_COOKIE, &session).await;
    page.assert_ok();
    page.assert_inertia()
        .has_count("overview.attention.value", 3)
        .equals(
            "overview.attention.value.0.definition",
            "org.example::sepsis_screening.v4.1.0",
        )
        .equals("overview.queues.value.commitPending", 2)
        .equals("overview.queues.value.timersOverdue", 1)
        .has_count("overview.cards.value", 3);
}

#[tokio::test]
async fn a_refused_read_is_drawn_as_its_failure_beside_the_others() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path("/ferrotask/operator/v1/queue"))
        .respond_with(ResponseTemplate::new(403).set_body_raw(
            r#"{"type":"about:blank","status":403,"codes":[{"code":"P-SCOPE"}]}"#,
            "application/problem+json",
        ))
        .mount(&console.ferrotask)
        .await;
    console.serve_fixtures().await.expect("the fixtures mount");
    let page = console.app.get("/").cookie(SESSION_COOKIE, &session).await;
    page.assert_ok();
    page.assert_inertia()
        .equals("overview.queues.state", "failed")
        .equals("overview.queues.failure.kind", "forbidden")
        .equals("overview.queues.failure.status", 403)
        .equals("overview.queues.failure.code", "P-SCOPE")
        .equals("overview.counts.state", "read");
}

#[tokio::test]
async fn an_unreachable_server_fails_every_part_and_still_draws_the_page() {
    let console = Console::unreachable().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    let page = console.app.get("/").cookie(SESSION_COOKIE, &session).await;
    page.assert_ok();
    page.assert_inertia()
        .equals("overview.counts.state", "failed")
        .equals("overview.counts.failure.kind", "unreachable")
        .equals("overview.queues.state", "failed")
        .equals("overview.cards.state", "failed");
}

#[tokio::test]
async fn the_first_answer_carries_the_page_as_plain_json() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    console.serve_fixtures().await.expect("the fixtures mount");
    let page = console.app.get("/").cookie(SESSION_COOKIE, &session).await;
    page.assert_ok();
    let text = page.text();
    assert!(
        text.contains(r#""component":"Overview""#) && text.contains(r#""counts":{"state":"read""#),
        "the release rehearsal reads the page from the document"
    );
}
