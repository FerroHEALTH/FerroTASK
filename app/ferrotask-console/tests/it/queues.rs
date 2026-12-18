// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The queues page's actions: the retry now of a commit pending point, and
//! the release or discard of the selected held points with one reason,
//! each its own decision (`docs/architecture.md` sections 25.8 and 25.10).

use ferrotask_operator_api::paths::REST;
use http::StatusCode;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::governance::mount_governance;
use crate::support::{Console, FIRST_TOKEN, assert_no_error_body, bearer, marked_entries, problem};

/// The synthetic point in `commit pending` of the governance fixture.
const PENDING: &str = "0c0a0000-0000-4000-8000-00000000c002";

/// The synthetic held point of the governance fixture.
const HELD: &str = "0c0a0000-0000-4000-8000-00000000c003";

/// A second synthetic held point, invented for a selection.
const SECOND: &str = "0c0a0000-0000-4000-8000-00000000c004";

/// Mounts the decision of `commit_id` answering `status` with `body`,
/// expected `times`.
async fn mount_decision(console: &Console, commit_id: &str, answer: ResponseTemplate, times: u64) {
    Mock::given(method("POST"))
        .and(path(format!("{REST}/held_commit/{commit_id}/decision")))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .respond_with(answer)
        .expect(times)
        .mount(&console.ferrotask)
        .await;
}

/// An answer of a decision, `outcome` as the server names it.
fn decided(outcome: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_string(format!(r#"{{"outcome":"{outcome}"}}"#))
}

#[tokio::test]
async fn a_held_point_has_its_checkbox_and_a_pending_one_its_retry() {
    let console = Console::start().await;
    mount_governance(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/queues", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(
        body.contains(&format!(
            "type=\"checkbox\" id=\"select-1\" name=\"commit_id\" value=\"{HELD}\""
        )),
        "the held point is selected by its checkbox"
    );
    assert!(
        !body.contains(&format!("name=\"commit_id\" value=\"{PENDING}\"")),
        "a pending point is never selected for a decision"
    );
    assert!(
        body.contains(&format!(
            "type=\"submit\" formaction=\"/queues/retry?retry={PENDING}\""
        )),
        "the pending point offers its retry now"
    );
    assert!(body.contains("action=\"/queues/held\""));
    assert!(body.contains("Release selected"));
    assert!(body.contains("Discard selected"));
}

#[tokio::test]
async fn releasing_the_selected_points_decides_each_with_the_one_reason() {
    let console = Console::start().await;
    mount_governance(&console).await;
    for point in [HELD, SECOND] {
        Mock::given(method("POST"))
            .and(path(format!("{REST}/held_commit/{point}/decision")))
            .and(body_string_contains("\"outcome\":\"release\""))
            .and(body_string_contains("\"reason\":\"synthetic recall over\""))
            .respond_with(decided("released"))
            .expect(1)
            .mount(&console.ferrotask)
            .await;
    }
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            "/queues/held",
            &cookie,
            &[
                ("commit_id", HELD),
                ("commit_id", SECOND),
                ("commit_id", HELD),
                ("outcome", "release"),
                ("reason", "synthetic recall over"),
            ],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/queues?done=released",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn a_discard_the_cdr_already_held_flashes_as_committed() {
    let console = Console::start().await;
    mount_governance(&console).await;
    mount_decision(&console, HELD, decided("discarded"), 1).await;
    mount_decision(&console, SECOND, decided("committed"), 1).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            "/queues/held",
            &cookie,
            &[
                ("commit_id", HELD),
                ("commit_id", SECOND),
                ("outcome", "discard"),
                ("reason", "synthetic reason"),
            ],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/queues?done=committed",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn a_decision_with_no_point_selected_is_refused_on_its_field() {
    let console = Console::start().await;
    mount_governance(&console).await;
    mount_decision(&console, HELD, decided("released"), 0).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/queues/held",
            &cookie,
            &[("outcome", "release"), ("reason", "synthetic reason")],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Select at least one held commit point."));
    assert_eq!(vec!["/queues"], marked_entries(&body));
}

#[tokio::test]
async fn a_decision_with_no_reason_is_refused_on_its_field() {
    let console = Console::start().await;
    mount_governance(&console).await;
    mount_decision(&console, HELD, decided("released"), 0).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/queues/held",
            &cookie,
            &[
                ("commit_id", HELD),
                ("outcome", "discard"),
                ("reason", "  "),
            ],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Give a reason."));
}

#[tokio::test]
async fn a_decision_no_button_names_is_refused_and_decides_nothing() {
    let console = Console::start().await;
    mount_governance(&console).await;
    mount_decision(&console, HELD, decided("released"), 0).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            "/queues/held",
            &cookie,
            &[
                ("commit_id", HELD),
                ("outcome", "commit"),
                ("reason", "why"),
            ],
        )
        .await;
    assert_eq!(StatusCode::BAD_GATEWAY, response.status());
}

#[tokio::test]
async fn a_point_whose_halt_still_holds_it_stops_the_run_and_names_it() {
    let console = Console::start().await;
    mount_governance(&console).await;
    mount_decision(&console, HELD, decided("released"), 1).await;
    mount_decision(&console, SECOND, problem(409, &[]), 1).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/queues/held",
            &cookie,
            &[
                ("commit_id", HELD),
                ("commit_id", SECOND),
                ("outcome", "release"),
                ("reason", "synthetic reason"),
            ],
        )
        .await;
    assert_eq!(StatusCode::CONFLICT, response.status());
    assert!(body.contains(SECOND), "the refused point is named");
    assert!(body.contains("One point before it was decided."));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_decision_without_the_role_draws_the_forbidden_page() {
    let console = Console::start().await;
    mount_governance(&console).await;
    mount_decision(&console, HELD, problem(403, &[]), 1).await;
    mount_decision(&console, SECOND, decided("released"), 0).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/queues/held",
            &cookie,
            &[
                ("commit_id", HELD),
                ("commit_id", SECOND),
                ("outcome", "release"),
                ("reason", "synthetic reason"),
            ],
        )
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert!(body.contains("You may not see this page"));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_retry_now_makes_the_pending_point_due() {
    let console = Console::start().await;
    mount_governance(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/pending_commit/{PENDING}/retry")))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            &format!("/queues/retry?retry={PENDING}"),
            &cookie,
            &[("reason", ""), ("commit_id", HELD)],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/queues?done=retried",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn a_retry_of_a_point_no_longer_pending_names_it() {
    let console = Console::start().await;
    mount_governance(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/pending_commit/{PENDING}/retry")))
        .respond_with(problem(409, &[]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(&format!("/queues/retry?retry={PENDING}"), &cookie, &[])
        .await;
    assert_eq!(StatusCode::CONFLICT, response.status());
    assert!(body.contains("No point was decided."));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_retry_without_the_role_draws_the_forbidden_page() {
    let console = Console::start().await;
    mount_governance(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/pending_commit/{PENDING}/retry")))
        .respond_with(problem(403, &[]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(&format!("/queues/retry?retry={PENDING}"), &cookie, &[])
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert_no_error_body(&body);
}
