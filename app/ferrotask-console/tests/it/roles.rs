// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The role refusal per page group: the server refuses an operator without
//! the operator role the instance pages, and one without a step's role the
//! settings and halt pages; the console answers each with its forbidden
//! page, drawing no data and no part of the server's body.

use ferrotask_operator_api::paths::{OPERATOR, REST};
use http::StatusCode;
use wiremock::Mock;
use wiremock::matchers::{method, path_regex};

use crate::support::{Console, FIRST_TOKEN, assert_no_error_body, header, problem};

/// Signs an operator in against a server that refuses every call with
/// `status`, and answers the console's answer to `GET page`.
async fn refused_page(page: &str, status: u16) -> (StatusCode, String, String) {
    let console = Console::start().await;
    for root in [OPERATOR, REST] {
        Mock::given(method("GET"))
            .and(path_regex(format!("^{root}/")))
            .respond_with(problem(status, &["synthetic-rule synthetic.path"]))
            .mount(&console.ferrotask)
            .await;
    }
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get(page, &cookie).await;
    (
        response.status(),
        header(&response, "location").to_owned(),
        body,
    )
}

#[tokio::test]
async fn the_instance_pages_are_refused_without_the_operator_role() {
    for page in [
        "/",
        "/instances/5b0e1c7a-0000-4000-8000-00000000a001",
        "/instances/5b0e1c7a-0000-4000-8000-00000000a001/history",
    ] {
        let (status, _, body) = refused_page(page, 403).await;
        assert_eq!(StatusCode::FORBIDDEN, status, "{page} is refused");
        assert!(body.contains("You may not see this page"), "{page}");
        assert_no_error_body(&body);
    }
}

#[tokio::test]
async fn the_settings_pages_are_refused_without_the_steps_role() {
    for page in ["/settings", "/settings/retention"] {
        let (status, _, body) = refused_page(page, 403).await;
        assert_eq!(StatusCode::FORBIDDEN, status, "{page} is refused");
        assert!(body.contains("You may not see this page"), "{page}");
        assert_no_error_body(&body);
    }
}

#[tokio::test]
async fn the_halt_pages_are_refused_without_the_steps_role() {
    let (status, _, body) = refused_page("/halts", 403).await;
    assert_eq!(StatusCode::FORBIDDEN, status);
    assert!(body.contains("You may not see this page"));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn the_governance_pages_are_refused_without_the_operator_role() {
    for page in crate::governance::pages() {
        let (status, _, body) = refused_page(&page, 403).await;
        assert_eq!(StatusCode::FORBIDDEN, status, "{page} is refused");
        assert!(body.contains("You may not see this page"), "{page}");
        assert_no_error_body(&body);
    }
}

#[tokio::test]
async fn the_definitions_pages_are_refused_without_their_plan_or_module_scope() {
    for page in crate::definitions::pages() {
        let (status, _, body) = refused_page(&page, 403).await;
        assert_eq!(StatusCode::FORBIDDEN, status, "{page} is refused");
        assert!(body.contains("You may not see this page"), "{page}");
        assert_no_error_body(&body);
    }
}

#[tokio::test]
async fn a_token_the_server_no_longer_takes_leads_to_the_sign_in() {
    let (status, location, _) = refused_page("/", 401).await;
    assert_eq!(StatusCode::SEE_OTHER, status);
    assert!(location.starts_with("/sign-in/unrenewed"), "{location}");
}

#[tokio::test]
async fn no_page_draws_an_error_body_for_any_refusal() {
    for status in [400_u16, 404, 409, 412, 422, 500, 503] {
        let pages = [
            "/",
            "/instances/5b0e1c7a-0000-4000-8000-00000000a001",
            "/instances/5b0e1c7a-0000-4000-8000-00000000a001/history",
            "/settings",
            "/settings/retention",
            "/halts",
        ]
        .map(String::from)
        .into_iter()
        .chain(crate::governance::pages())
        .chain(crate::definitions::pages());
        for page in pages {
            let (answered, _, body) = refused_page(&page, status).await;
            assert!(
                answered.is_client_error() || answered.is_server_error(),
                "{page} answers {answered} for {status}"
            );
            assert_no_error_body(&body);
            assert!(
                !body.contains("synthetic-rule"),
                "{page} draws a violation of a read for {status}"
            );
        }
    }
}

// NOTE: RFC 6750 §3.1, `insufficient_scope`, and docs/architecture.md section 12: a page needs
// the scope of its area's routes, a definitions page the plan- or module- scope.
#[tokio::test]
async fn a_page_is_refused_without_the_scope_its_area_needs() {
    for (area, page, scope) in [
        (
            "definitions",
            "/definitions",
            "user/plan-*.r user/module-*.r",
        ),
        (
            "definitions",
            "/definitions/synthetic-plan-1",
            "user/plan-*.r",
        ),
        ("operations", "/", "user/admin-operator.r"),
        ("operations", "/deployments", "user/admin-operator.r"),
        ("operations", "/settings", "user/admin-setting.r"),
        ("operations", "/halts", "user/admin-halt.r"),
    ] {
        let console = Console::start().await;
        for root in [OPERATOR, REST] {
            Mock::given(method("GET"))
                .and(path_regex(format!("^{root}/")))
                .respond_with(problem(403, &[]).insert_header(
                    "www-authenticate",
                    format!(r#"Bearer error="insufficient_scope", scope="{scope}""#),
                ))
                .mount(&console.ferrotask)
                .await;
        }
        let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
        let (response, body) = console.get(page, &cookie).await;
        assert_eq!(
            StatusCode::FORBIDDEN,
            response.status(),
            "the {area} page {page} is refused"
        );
        assert!(body.contains("You may not see this page"), "{page}");
        assert!(!body.contains(scope), "{page} draws the server's scope");
        assert_no_error_body(&body);
    }
}
