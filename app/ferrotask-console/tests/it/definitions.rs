// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definitions lists over a `wiremock` FerroTASK server: each tab asks
//! `GET /definition` for its kind, the lifecycle filter and the page ride
//! along, and each row names its kind and lifecycle state.

use ferrotask_operator_api::artefact::Artefact;
use laravel::testing::MakesHttpRequests as _;
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Console, SESSION_COOKIE, fixture};

/// The REST API's listing.
const LIST: &str = "/ferrotask/rest/openehr/v1/definition";

#[tokio::test]
async fn every_definition_is_listed_by_upload_on_the_first_page() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path(LIST))
        .and(query_param_is_missing("kind"))
        .and(query_param_is_missing("class"))
        .and(query_param_is_missing("lifecycle_state"))
        .and(query_param("offset", "0"))
        .and(query_param("fetch", "26"))
        .and(query_param("sort", "uploaded"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("definitions.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get("/definitions")
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Definitions/Index")
        .equals("listing.tab", "all")
        .equals("listing.page", 0)
        .equals("listing.size", 25)
        .has_count("listing.listed.value.definitions", 14)
        .equals("listing.listed.value.more", false)
        .equals("listing.listed.value.definitions.0.kind", "workPlan")
        .equals(
            "listing.listed.value.definitions.0.lifecycle",
            "release_candidate",
        )
        .equals("listing.listed.value.definitions.2.kind", "module")
        .equals("listing.listed.value.definitions.5.kind", "taskDefinition")
        .equals("listing.listed.value.definitions.10.approval", "retired");
}

#[tokio::test]
async fn a_tab_asks_for_its_kind_with_the_lifecycle_state_and_the_page() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    for (tab, kind, class) in [
        ("work-plans", "tp", Some("WORK_PLAN")),
        ("modules", "cds", None),
        ("task-definitions", "tp", Some("TASK_DEFINITION")),
    ] {
        let asked = Mock::given(method("GET"))
            .and(path(LIST))
            .and(query_param("kind", kind))
            .and(query_param("lifecycle_state", "published"))
            .and(query_param("offset", "50"))
            .and(query_param("fetch", "51"))
            .and(query_param("sort", "definition"))
            .and(query_param("order", "desc"));
        let asked = match class {
            Some(class) => asked.and(query_param("class", class)),
            None => asked.and(query_param_is_missing("class")),
        };
        let mounted = asked
            .respond_with(ResponseTemplate::new(200).set_body_raw("[]", "application/json"))
            .expect(1)
            .mount_as_scoped(&console.ferrotask)
            .await;
        let page = console
            .app
            .get(format!(
                "/definitions/{tab}?lifecycle=published&page=1&size=50&sort=definition&order=desc"
            ))
            .cookie(SESSION_COOKIE, &session)
            .await;
        page.assert_ok();
        page.assert_inertia()
            .equals("listing.lifecycle", "published")
            .equals("listing.page", 1)
            .equals("listing.size", 50)
            .equals("listing.order.key", "definition")
            .has_count("listing.listed.value.definitions", 0);
        drop(mounted);
    }
}

#[tokio::test]
async fn a_page_past_the_size_says_another_follows() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    let one = fixture("definitions.json").expect("a fixture");
    let read: Vec<Artefact> = serde_json::from_str(&one).expect("the fixture reads");
    let first = read.first().expect("a definition").clone();
    let many: Vec<Artefact> = std::iter::repeat_n(first, 26).collect();
    Mock::given(method("GET"))
        .and(path(LIST))
        .respond_with(ResponseTemplate::new(200).set_body_json(many))
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get("/definitions")
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_inertia()
        .has_count("listing.listed.value.definitions", 25)
        .equals("listing.listed.value.more", true);
}

#[tokio::test]
async fn a_refused_listing_is_drawn_as_its_failure() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("GET"))
        .and(path(LIST))
        .respond_with(ResponseTemplate::new(403).set_body_raw(
            r#"{"type":"about:blank","status":403,"codes":[{"code":"P-SCOPE"}]}"#,
            "application/problem+json",
        ))
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get("/definitions/modules")
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .equals("listing.tab", "modules")
        .equals("listing.listed.state", "failed")
        .equals("listing.listed.failure.kind", "forbidden")
        .equals("listing.listed.failure.status", 403)
        .equals("listing.listed.failure.code", "P-SCOPE");
}

#[tokio::test]
async fn a_list_refuses_what_it_does_not_admit() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    for query in [
        "lifecycle=draft",
        "lifecycle=published&lifecycle=rejected",
        "page=-1",
        "size=10",
        "size=50&size=100",
        "page=1001",
        "page=two",
        "sort=approval_state",
        "author=author-1",
    ] {
        console
            .app
            .get(format!("/definitions?{query}"))
            .cookie(SESSION_COOKIE, &session)
            .await
            .assert_status(400);
    }
    console
        .app
        .get("/definitions/executions")
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_status(404);
}
