// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A post whose form the console cannot read answers `400 Bad Request`
//! with the console's own page, never a server refusal (RFC 9110 section
//! 15.5.1): one route of each page that posts a form.

use http::StatusCode;

use crate::support::{Console, FIRST_TOKEN, assert_no_error_body};

/// The synthetic artefact every lifecycle post names.
const ARTEFACT: &str = "synthetic-malformed-artefact";

/// One route of each page that posts a form, with a body it cannot read:
/// a field the form reads once, posted twice.
fn malformed_posts() -> Vec<(String, &'static [(&'static str, &'static str)])> {
    vec![
        (String::from("/"), &[("page", "1"), ("page", "2")]),
        (
            String::from("/instances/0c0a0000-0000-4000-8000-00000000d001/history"),
            &[("page", "1"), ("page", "2")],
        ),
        (
            String::from("/settings/automation"),
            &[("version", "1"), ("version", "2")],
        ),
        (
            String::from("/change-requests/1/decision"),
            &[("state", "approved"), ("state", "refused")],
        ),
        (
            String::from("/settings/roles/operator"),
            &[("claim", "a"), ("claim", "b")],
        ),
        (
            String::from("/definitions"),
            &[("page", "1"), ("page", "2")],
        ),
        (
            format!("/definitions/{ARTEFACT}/compare"),
            &[("with", "a"), ("with", "b")],
        ),
        (
            format!("/definitions/{ARTEFACT}/lifecycle"),
            &[("state", "a"), ("state", "b")],
        ),
        (String::from("/task-definitions"), &[("q", "a"), ("q", "b")]),
        (
            String::from("/deployments"),
            &[("page", "1"), ("page", "2")],
        ),
        (
            String::from("/deployments/automation"),
            &[("version", "1"), ("version", "2")],
        ),
        (String::from("/halts/set"), &[("id", "a"), ("id", "b")]),
        (String::from("/queues"), &[("page", "1"), ("page", "2")]),
        (String::from("/rates"), &[("page", "1"), ("page", "2")]),
        (String::from("/audit"), &[("page", "1"), ("page", "2")]),
    ]
}

/// Asserts that `body`, answered with `status`, is the console's own page
/// for a form it could not read.
fn assert_malformed(route: &str, status: StatusCode, body: &str) {
    assert_eq!(StatusCode::BAD_REQUEST, status, "{route}");
    assert!(
        body.contains("The form could not be read"),
        "{route} says the form could not be read"
    );
    assert!(
        !body.contains("FerroTASK refused the request"),
        "{route} blames no server refusal"
    );
    assert_no_error_body(body);
}

#[tokio::test]
async fn a_form_posted_twice_over_answers_400_on_each_page_that_posts() {
    let console = Console::start().await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    for (route, form) in malformed_posts() {
        let (response, body) = console.post(&route, &cookie, form).await;
        assert_malformed(&route, response.status(), &body);
    }
}

#[tokio::test]
async fn a_held_decision_with_no_outcome_answers_400() {
    let console = Console::start().await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post("/queues/held", &cookie, &[("reason", "synthetic reason")])
        .await;
    assert_malformed("/queues/held", response.status(), &body);
}

#[tokio::test]
async fn a_change_decision_naming_no_state_answers_400() {
    let console = Console::start().await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/change-requests/1/decision",
            &cookie,
            &[("state", "pending")],
        )
        .await;
    assert_malformed("/change-requests/1/decision", response.status(), &body);
}

#[tokio::test]
async fn a_switch_naming_no_version_answers_400() {
    let console = Console::start().await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/deployments/automation",
            &cookie,
            &[("version", "synthetic"), ("unattended_clinical", "off")],
        )
        .await;
    assert_malformed("/deployments/automation", response.status(), &body);
}

#[tokio::test]
async fn a_retry_naming_no_point_answers_400() {
    let console = Console::start().await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.post("/queues/retry", &cookie, &[]).await;
    assert_malformed("/queues/retry", response.status(), &body);
}
