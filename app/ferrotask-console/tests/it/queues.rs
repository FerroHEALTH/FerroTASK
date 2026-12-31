// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Queues page and its moves over a `wiremock` FerroTASK server: each
//! tab lists the points of its waiting state, a retry asks for each named
//! point, and a decision on held points sends its outcome and reason once
//! per point.

use ferrotask_operator_api::governance::CommitPointPage;
use ferrotask_operator_api::halt::{PointDecision, PointOutcome};
use laravel::testing::MakesHttpRequests as _;
use serde::Serialize;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Console, SESSION_COOKIE, fixture};

/// The commit points of the operator API.
const POINTS: &str = "/ferrotask/operator/v1/commit_point";

/// Two invented commit points.
const FIRST: &str = "81e2c4d0-7a1b-4c2d-9e3f-0a1b2c3d4e7d";
const SECOND: &str = "0c47e9f2-3b5a-4d6c-8e7f-1a2b3c4d5e19";

/// What the Queues page posts: the points and, for held points, the outcome and the reason.
#[derive(Serialize)]
struct Posted<'a> {
    points: &'a [&'a str],
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
}

/// Mounts the queue report.
async fn serve_queue(console: &Console) {
    Mock::given(method("GET"))
        .and(path("/ferrotask/operator/v1/queue"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("queue.json").expect("a fixture"),
            "application/json",
        ))
        .mount(&console.ferrotask)
        .await;
}

#[tokio::test]
async fn the_queues_list_the_points_in_commit_pending() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    serve_queue(&console).await;
    Mock::given(method("GET"))
        .and(path(POINTS))
        .and(query_param("state", "commit_pending"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("commit-points.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get("/queues")
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .component("Queues")
        .equals("page.tab", "commit_pending")
        .equals("page.report.value.queues.commitPending", 2)
        .has_count("page.points.value", 2)
        .equals("page.points.value.0.cdrStatus", 503)
        .equals("page.points.value.0.refusal", "unavailable")
        .equals("page.points.value.0.request", "req-4b19-a2c0");
}

#[tokio::test]
async fn the_held_tab_lists_the_held_points() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    serve_queue(&console).await;
    Mock::given(method("GET"))
        .and(path(POINTS))
        .and(query_param("state", "held"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("commit-points-held.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get("/queues/held")
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .equals("page.tab", "held")
        .has_count("page.points.value", 0);
}

#[tokio::test]
async fn a_retry_asks_for_each_point_and_goes_back() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    for point in [FIRST, SECOND] {
        Mock::given(method("POST"))
            .and(path(format!(
                "/ferrotask/rest/openehr/v1/pending_commit/{point}/retry"
            )))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&console.ferrotask)
            .await;
    }
    let answer = console
        .app
        .post("/queues/retry")
        .json(Posted {
            points: &[FIRST, SECOND],
            outcome: None,
            reason: None,
        })
        .from("/queues")
        .cookie(SESSION_COOKIE, &session)
        .await;
    answer.assert_redirect();
    answer.assert_session_has("notice", "pointsRetried");
}

#[tokio::test]
async fn a_decision_sends_its_outcome_and_reason_once_per_point() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    for point in [FIRST, SECOND] {
        Mock::given(method("POST"))
            .and(path(format!(
                "/ferrotask/rest/openehr/v1/held_commit/{point}/decision"
            )))
            .and(body_json(PointDecision {
                outcome: PointOutcome::Release,
                reason: String::from("the CDR maintenance window ended"),
            }))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw(r#"{"decided":"released"}"#, "application/json"),
            )
            .expect(1)
            .mount(&console.ferrotask)
            .await;
    }
    let answer = console
        .app
        .post("/queues/held")
        .json(Posted {
            points: &[FIRST, SECOND],
            outcome: Some("release"),
            reason: Some("the CDR maintenance window ended"),
        })
        .from("/queues/held")
        .cookie(SESSION_COOKIE, &session)
        .await;
    answer.assert_redirect();
    answer.assert_session_has("notice", "pointsReleased");
}

#[tokio::test]
async fn a_refused_decision_is_brought_back_as_its_failure() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("POST"))
        .and(path(format!(
            "/ferrotask/rest/openehr/v1/held_commit/{FIRST}/decision"
        )))
        .respond_with(ResponseTemplate::new(409).set_body_raw(
            r#"{"type":"about:blank","status":409,"title":"the point is not held"}"#,
            "application/problem+json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let answer = console
        .app
        .post("/queues/held")
        .json(Posted {
            points: &[FIRST],
            outcome: Some("discard"),
            reason: Some("entered for a test patient"),
        })
        .from("/queues/held")
        .cookie(SESSION_COOKIE, &session)
        .await;
    answer.assert_redirect();
    answer.assert_session_has(
        "actionFailure",
        app::ferrotask::Failure {
            kind: app::ferrotask::FailureKind::Refused,
            status: Some(409),
            code: None,
        },
    );
}

#[tokio::test]
async fn a_decision_without_a_reason_is_refused_before_any_call() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    console
        .app
        .post("/queues/held")
        .json(Posted {
            points: &[FIRST],
            outcome: Some("release"),
            reason: Some(""),
        })
        .from("/queues/held")
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_invalid(&["reason"]);
    console
        .app
        .post("/queues/retry")
        .json(Posted {
            points: &["not-a-uid"],
            outcome: None,
            reason: None,
        })
        .from("/queues")
        .cookie(SESSION_COOKIE, &session)
        .await
        .assert_invalid(&["points.0"]);
}

#[tokio::test]
async fn a_held_point_names_its_execution_and_no_patient() {
    let console = Console::start().await.expect("the console starts");
    let (session, _) = console.sign_in().await.expect("the operator signs in");
    serve_queue(&console).await;
    Mock::given(method("GET"))
        .and(path(POINTS))
        .and(query_param("state", "held"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            fixture("commit-points-held-three.json").expect("a fixture"),
            "application/json",
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let page = console
        .app
        .get("/queues/held")
        .cookie(SESSION_COOKIE, &session)
        .await;
    page.assert_ok();
    page.assert_inertia()
        .has_count("page.points.value", 3)
        .equals(
            "page.points.value.0.execution",
            "4f2a91c0-6b1e-4d3a-9f7e-2c8d5b1a0e11",
        )
        .equals(
            "page.points.value.2.decision",
            "0b9c8d7e-1a4f-4e6b-8c9d-0f2e3a4b5c63",
        )
        .equals("page.points.value.0.refusal", "restored");
    let listed: CommitPointPage =
        serde_json::from_str(&fixture("commit-points-held-three.json").expect("a fixture"))
            .expect("the operator API's type");
    let shown =
        serde_json::to_string(&app::views::queues::points(listed)).expect("the view's JSON");
    for name in ["ehr", "patient", "subject"] {
        assert!(!shown.contains(name), "the list names `{name}`");
    }
}
