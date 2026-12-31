// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executions list, an execution's page, its history and its records
//! over a `wiremock` FerroTASK server: each tab asks the operator API for
//! its executions, the list carries its place as continuations, and an
//! execution's records are named by their definition items.

use laravel::testing::MakesHttpRequests as _;
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Console, SESSION_COOKIE, fixture};

/// The operator API's executions.
const LIST: &str = "/ferrotask/operator/v1/work_plan_execution";

/// The invented execution of the fixtures.
const UID: &str = "4f2a91c0-6b1e-4d3a-9f7e-2c8d5b1a0e11";

/// Answers `at` with the fixture `name`, once at least.
async fn answer(console: &Console, at: &str, name: &str) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(fixture(name).expect("a fixture"), "application/json"),
        )
        .mount(&console.ferrotask)
        .await;
}

#[tokio::test]
async fn the_list_opens_on_the_executions_that_need_attention() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path(LIST))
        .and(query_param("attention", "true"))
        .and(query_param("fetch", "25"))
        .and(query_param_is_missing("continuation"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("executions-attention.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    console.serve_fixtures().await.expect("the fixtures mount");
    let page = console
        .app
        .get("/executions")
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Executions/Index")
        .equals("listing.tab", "attention")
        .equals("listing.counts.value.attention", 4)
        .has_count("listing.page.value.executions", 4)
        .equals("listing.page.value.executions.0.uid", UID)
        .equals("listing.order.key", "created");
}

#[tokio::test]
async fn the_ended_tab_asks_for_every_terminal_status_after_the_trail() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path(LIST))
        .and(query_param("status", "completed"))
        .and(query_param("status", "entered_in_error"))
        .and(query_param("continuation", "second"))
        .and(query_param("sort", "status"))
        .and(query_param("order", "desc"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"executions":[],"continuation":"third"}"#,
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    console.serve_fixtures().await.expect("the fixtures mount");
    let page = console
        .app
        .get("/executions?tab=ended&sort=status&order=desc&trail=first&trail=second")
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .equals("listing.tab", "ended")
        .equals("listing.page.value.next", "third")
        .has_count("listing.trail", 2)
        .equals("listing.order.descending", true);
}

#[tokio::test]
async fn the_list_refuses_a_status_filter_outside_the_all_tab() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    for query in [
        "tab=active&status=failed",
        "tab=later",
        "sort=owner",
        "size=10",
    ] {
        console
            .app
            .get(format!("/executions?{query}"))
            .cookie(SESSION_COOKIE, &session)
            .await
            .assert_status(400);
    }
}

#[tokio::test]
async fn an_execution_names_its_overdue_item_and_its_first_ten_events() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    answer(&console, &format!("{LIST}/{UID}"), "execution.json").await;
    Mock::given(method("GET"))
        .and(path(format!("{LIST}/{UID}/history")))
        .and(query_param("offset", "0"))
        .and(query_param("fetch", "11"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("history.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get(format!("/executions/{UID}"))
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Executions/Show")
        .equals("page.execution.value.alarms.0.kind", "overdue")
        .equals("page.execution.value.alarms.0.item", "draw_lactate")
        .equals("page.execution.value.alarms.1.kind", "documentWaits")
        .equals("page.execution.value.alarms.1.item", "qsofa_score")
        .has_count("page.execution.value.alarms", 2)
        .has_count("page.history.value.rows", 10)
        .equals("page.history.value.more", true)
        .equals("page.history.value.rows.0.target", "execution")
        .equals("page.history.value.rows.1.target", "main_plan")
        .equals("page.history.value.rows.5.target", "triage");
}

#[tokio::test]
async fn an_execution_the_server_does_not_know_is_not_found() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path(format!("{LIST}/{UID}")))
        .respond_with(ResponseTemplate::new(404))
        .mount(&console.ferrotask)
        .await;
    answer(&console, &format!("{LIST}/{UID}/history"), "history.json").await;
    console
        .app
        .get(format!("/executions/{UID}"))
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_status(404);
}

#[tokio::test]
async fn an_address_that_is_no_uid_reads_nothing() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    console
        .app
        .get("/executions/not-a-uid")
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_status(404);
}

#[tokio::test]
async fn a_history_page_reads_from_its_offset() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    answer(&console, &format!("{LIST}/{UID}"), "execution.json").await;
    Mock::given(method("GET"))
        .and(path(format!("{LIST}/{UID}/history")))
        .and(query_param("offset", "50"))
        .and(query_param("fetch", "26"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("history.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get(format!("/executions/{UID}/history?page=2"))
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Executions/History")
        .equals("page.history.value.page", 2)
        .equals("page.history.value.more", false)
        .has_count("page.history.value.rows", 11);
}

#[tokio::test]
async fn a_history_page_takes_the_size_the_reader_picked() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    answer(&console, &format!("{LIST}/{UID}"), "execution.json").await;
    Mock::given(method("GET"))
        .and(path(format!("{LIST}/{UID}/history")))
        .and(query_param("offset", "100"))
        .and(query_param("fetch", "101"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("history.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get(format!("/executions/{UID}/history?page=1&size=100"))
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .equals("page.history.value.page", 1)
        .equals("page.history.value.size", 100);
    console
        .app
        .get(format!("/executions/{UID}/history?size=30"))
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_status(400);
}

#[tokio::test]
async fn the_list_asks_for_the_size_the_reader_picked() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path(LIST))
        .and(query_param("fetch", "50"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"executions":[],"continuation":null}"#,
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    console.serve_fixtures().await.expect("the fixtures mount");
    let page = console
        .app
        .get("/executions?size=50")
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia().equals("listing.size", 50);
}

#[tokio::test]
async fn a_proposal_is_named_by_the_item_it_targets() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    answer(&console, &format!("{LIST}/{UID}"), "execution.json").await;
    let page = console
        .app
        .get(format!("/executions/{UID}/records/proposals"))
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Executions/Records")
        .equals("tab", "proposals")
        .equals("execution.value.proposals.0.target", "qsofa_score")
        .equals("execution.value.plans.0.items", 5)
        .equals("execution.value.items.2.overdue", true)
        .equals("execution.value.items.3.overdue", false);
    console
        .app
        .get(format!("/executions/{UID}/records/owners"))
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_status(404);
}
