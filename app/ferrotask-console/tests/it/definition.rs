// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A definition's page over a `wiremock` FerroTASK server: each tab reads
//! the artefact and what the tab shows, its approval records, its load
//! report or its other versions, and an artefact the server does not know
//! is not found.

use ferrotask_operator_api::artefact::{ApprovalRecord, Described, LoadReport};
use laravel::testing::MakesHttpRequests as _;
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Console, SESSION_COOKIE, fixture};

/// The REST API's definition tree.
const TREE: &str = "/ferrotask/rest/openehr/v1/definition";

/// The release candidate of the work plan the fixtures hold.
const PLAN: &str = "org.example.ward::openEHR-PROC-WORK_PLAN.sepsis_screening.v4.2.0-rc.1";

/// The published decision module the fixtures hold.
const MODULE: &str = "org.example.ward::qsofa.v2.0.0";

/// The published task definition the fixtures hold.
const TASK: &str = "org.example.ward::openEHR-PROC-TASK_DEFINITION.venous_blood.v1.0.0";

/// Answers `GET {route}` with the fixture `name`, once.
async fn answer(console: &Console, route: &str, name: &str) {
    Mock::given(method("GET"))
        .and(path(route))
        .and(query_param_is_missing("view"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(fixture(name).expect("a fixture"), "application/json"),
        )
        .expect(1)
        .mount(&console.ferrotask)
        .await;
}

/// Answers the load report of `id` with the fixture `name`, once.
async fn report(console: &Console, id: &str, name: &str) {
    Mock::given(method("GET"))
        .and(path(format!("{TREE}/{id}")))
        .and(query_param("view", "load_report"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(fixture(name).expect("a fixture"), "application/json"),
        )
        .expect(1)
        .mount(&console.ferrotask)
        .await;
}

#[test]
fn every_fixture_reads_as_the_server_answers() {
    for name in ["sepsis_screening", "qsofa", "venous_blood"] {
        let described: Result<Described, _> =
            serde_json::from_str(&fixture(&format!("definition-{name}.json")).expect("a fixture"));
        assert!(described.is_ok(), "definition-{name}.json");
        let report: Result<LoadReport, _> =
            serde_json::from_str(&fixture(&format!("load-report-{name}.json")).expect("a fixture"));
        assert!(report.is_ok(), "load-report-{name}.json");
        let records: Result<Vec<ApprovalRecord>, _> =
            serde_json::from_str(&fixture(&format!("approvals-{name}.json")).expect("a fixture"));
        assert!(records.is_ok(), "approvals-{name}.json");
    }
}

#[tokio::test]
async fn a_release_candidate_is_named_and_waits_for_its_signer() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    answer(
        &console,
        &format!("{TREE}/{PLAN}"),
        "definition-sepsis_screening.json",
    )
    .await;
    Mock::given(method("GET"))
        .and(path(TREE))
        .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get(format!("/definition/{PLAN}"))
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Definitions/Show")
        .equals("page.tab", "overview")
        .equals("page.definition.value.name", "Sepsis screening")
        .equals("page.definition.value.next", "sign")
        .equals("page.definition.value.notStarted.0.class", "DECISION_TASK")
        .equals("page.definition.value.notStarted.0.count", 1)
        .equals("page.definition.value.definition.kind", "workPlan")
        .equals("page.body.tab", "overview")
        .equals("page.body.usedBy", None::<u8>);
}

#[tokio::test]
async fn a_task_definition_lists_the_work_plans_that_use_it() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    answer(
        &console,
        &format!("{TREE}/{TASK}"),
        "definition-venous_blood.json",
    )
    .await;
    Mock::given(method("GET"))
        .and(path(TREE))
        .and(query_param("dependency", TASK))
        .and(query_param("sort", "uploaded"))
        .and(query_param("order", "desc"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("definitions.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get(format!("/definition/{TASK}"))
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Definitions/Show")
        .equals("page.definition.value.name", "Draw venous blood")
        .equals("page.definition.value.next", "deploy")
        .equals("page.body.usedBy.state", "read")
        .has_count("page.body.usedBy.value", 14);
}

#[tokio::test]
async fn the_approvals_tab_marks_what_is_in_force() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    answer(
        &console,
        &format!("{TREE}/{MODULE}"),
        "definition-qsofa.json",
    )
    .await;
    answer(
        &console,
        &format!("{TREE}/{MODULE}/approval"),
        "approvals-qsofa.json",
    )
    .await;
    let page = console
        .app
        .get(format!("/definition/{MODULE}/approvals"))
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Definitions/Show")
        .equals("page.tab", "approvals")
        .equals("page.definition.value.name", "qsofa")
        .has_count("page.body.records.value", 3)
        .equals("page.body.records.value.0.kind", "withdrawal")
        .equals("page.body.records.value.0.inForce", false)
        .equals("page.body.records.value.1.kind", "grant")
        .equals("page.body.records.value.1.inForce", true)
        .equals("page.body.records.value.2.kind", "approval")
        .equals("page.body.records.value.2.inForce", true)
        .equals("page.body.records.value.2.covers.0", "alert: advise");
}

#[tokio::test]
async fn the_automation_tab_names_each_move_by_its_item() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    answer(
        &console,
        &format!("{TREE}/{PLAN}"),
        "definition-sepsis_screening.json",
    )
    .await;
    report(&console, PLAN, "load-report-sepsis_screening.json").await;
    answer(
        &console,
        &format!("{TREE}/{PLAN}/approval"),
        "approvals-sepsis_screening.json",
    )
    .await;
    let page = console
        .app
        .get(format!("/definition/{PLAN}/automation"))
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Definitions/Show")
        .equals("page.body.tab", "automation")
        .has_count("page.body.report.value.moves", 5)
        .equals("page.body.report.value.moves.0.item", "Triage")
        .equals("page.body.report.value.moves.1.item", "qSOFA of 2 or more")
        .equals("page.body.report.value.moves.3.item", "Start antibiotics")
        .equals("page.body.report.value.moves.3.authorisationLifts", true)
        .has_count("page.body.grants.value", 0);
}

#[tokio::test]
async fn the_history_tab_lists_every_version_of_the_concept_latest_first() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    answer(
        &console,
        &format!("{TREE}/{PLAN}"),
        "definition-sepsis_screening.json",
    )
    .await;
    answer(
        &console,
        &format!("{TREE}/{PLAN}/approval"),
        "approvals-sepsis_screening.json",
    )
    .await;
    Mock::given(method("GET"))
        .and(path(TREE))
        .and(query_param("kind", "tp"))
        .and(query_param("class", "WORK_PLAN"))
        .and(query_param("namespace", "org.example.ward"))
        .and(query_param("concept", "sepsis_screening"))
        .and(query_param("sort", "uploaded"))
        .and(query_param("order", "desc"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("definitions.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get(format!("/definition/{PLAN}/history"))
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Definitions/Show")
        .equals("page.body.tab", "history")
        .equals("page.body.versions.state", "read")
        .equals("page.body.records.state", "read");
}

#[tokio::test]
async fn an_artefact_the_server_does_not_know_is_not_found() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path(format!("{TREE}/{MODULE}")))
        .respond_with(ResponseTemplate::new(404))
        .mount(&console.ferrotask)
        .await;
    console
        .app
        .get(format!("/definition/{MODULE}"))
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_status(404);
}

#[tokio::test]
async fn an_address_that_is_no_identifier_or_tab_reads_nothing() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    for address in [
        "/definition/qsofa.v2.0.0".to_owned(),
        "/definition/org.example::qsofa%3Fview=load_report".to_owned(),
        format!("/definition/{MODULE}/tests"),
    ] {
        console
            .app
            .get(&address)
            .cookie(SESSION_COOKIE, &session)
            .await
            .assert_status(404);
    }
}

#[tokio::test]
async fn a_heading_the_server_refuses_is_drawn_as_its_failure() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path(format!("{TREE}/{MODULE}")))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get(format!("/definition/{MODULE}"))
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Definitions/Show")
        .equals("page.definition.state", "failed")
        .equals("page.definition.failure.status", 503)
        .equals("page.body", None::<u8>);
}
