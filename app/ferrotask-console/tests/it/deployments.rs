// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The deployments page's automation policy switch: turning it off takes
//! effect at once, turning it on waits for a clinical approver, and each
//! refusal of the server is drawn in the console's words
//! (`docs/architecture.md` section 25.11).

use ferrotask_operator_api::paths::{OPERATOR, REST};
use ferrotask_operator_api::settings::schema::Automation;
use http::StatusCode;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::governance::json;
use crate::support::{Console, FIRST_TOKEN, assert_no_error_body, bearer, problem};

/// The settings version of the synthetic `automation` row.
const VERSION: &str = "4";

/// Mounts the deployments and the `automation` group with its switch `on`.
async fn mount_switch(console: &Console, on: bool) {
    let automation = json(&Automation {
        unattended_clinical: on,
    });
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/deployment")))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"deployments":[]}"#))
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/setting")))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"[{{"group":"automation","version":{VERSION},"schema_version":1,"value":{automation}}}]"#
        )))
        .mount(&console.ferrotask)
        .await;
}

/// Mounts the proposal of `unattended_clinical` as `on`, answered by
/// `answer`, expected `times`.
async fn mount_proposal(console: &Console, on: bool, answer: ResponseTemplate, times: u64) {
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request")))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .and(header("if-match", "\"automation::4\""))
        .and(body_string_contains("\"group\":\"automation\""))
        .and(body_string_contains(format!(
            "\"unattended_clinical\":{on}"
        )))
        .respond_with(answer)
        .expect(times)
        .mount(&console.ferrotask)
        .await;
}

#[tokio::test]
async fn a_switch_that_is_off_offers_the_proposal_in_a_confirmation() {
    let console = Console::start().await;
    mount_switch(&console, false).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/deployments", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(
        body.contains("commandfor=\"automation-on\""),
        "the trigger opens the dialog"
    );
    assert!(body.contains("<dialog id=\"automation-on\""));
    assert!(body.contains("action=\"/deployments/automation\""));
    assert!(body.contains("name=\"unattended_clinical\" value=\"on\""));
    assert!(body.contains("name=\"version\" value=\"4\""));
    assert!(
        !body.contains("value=\"off\""),
        "no move to the state in force"
    );
}

#[tokio::test]
async fn a_switch_that_is_on_offers_turning_it_off_with_no_confirmation() {
    let console = Console::start().await;
    mount_switch(&console, true).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/deployments", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("name=\"unattended_clinical\" value=\"off\""));
    assert!(!body.contains("<dialog id=\"automation-on\""));
}

#[tokio::test]
async fn turning_the_switch_off_takes_effect_at_once() {
    let console = Console::start().await;
    mount_switch(&console, true).await;
    mount_proposal(&console, false, ResponseTemplate::new(200), 1).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            "/deployments/automation",
            &cookie,
            &[("version", VERSION), ("unattended_clinical", "off")],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/deployments?done=applied",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn turning_the_switch_on_waits_for_its_approver() {
    let console = Console::start().await;
    mount_switch(&console, false).await;
    mount_proposal(&console, true, ResponseTemplate::new(201).set_body_string(
        r#"{"uid":9,"kind":"setting","group":"automation","replaces":4,"proposer":"first-subject","value":{"unattended_clinical":true}}"#,
    ), 1)
    .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            "/deployments/automation",
            &cookie,
            &[("version", VERSION), ("unattended_clinical", "on")],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/deployments?done=proposed",
        crate::support::header(&response, "location")
    );
    let (_, body) = console.get("/deployments?done=proposed", &cookie).await;
    assert!(body.contains("waits for a second person to approve it"));
}

#[tokio::test]
async fn a_switch_changed_meanwhile_is_answered_as_stale() {
    let console = Console::start().await;
    mount_switch(&console, false).await;
    mount_proposal(&console, true, problem(412, &[]), 1).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            "/deployments/automation",
            &cookie,
            &[("version", VERSION), ("unattended_clinical", "on")],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/deployments?done=stale",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn a_switch_the_server_refuses_draws_its_field_paths_and_no_body() {
    let console = Console::start().await;
    mount_switch(&console, false).await;
    mount_proposal(
        &console,
        true,
        problem(
            422,
            &["the CDR does not declare the capability unattended_clinical"],
        ),
        1,
    )
    .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/deployments/automation",
            &cookie,
            &[("version", VERSION), ("unattended_clinical", "on")],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("The switch was not changed."));
    assert!(
        body.contains("unattended_clinical"),
        "the field path is drawn"
    );
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_switch_without_the_role_draws_the_forbidden_page() {
    let console = Console::start().await;
    mount_switch(&console, false).await;
    mount_proposal(&console, true, problem(403, &[]), 1).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/deployments/automation",
            &cookie,
            &[("version", VERSION), ("unattended_clinical", "on")],
        )
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert!(body.contains("You may not see this page"));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_malformed_switch_is_refused_before_any_call() {
    let console = Console::start().await;
    mount_switch(&console, false).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request")))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    for form in [
        [("version", VERSION), ("unattended_clinical", "true")],
        [("version", VERSION), ("unattended_clinical", "")],
        [("version", "four"), ("unattended_clinical", "off")],
    ] {
        let (response, _) = console
            .post("/deployments/automation", &cookie, &form)
            .await;
        assert_eq!(StatusCode::BAD_REQUEST, response.status(), "{form:?}");
    }
}

#[tokio::test]
async fn the_deployments_page_marks_its_own_operations_tab() {
    let console = Console::start().await;
    mount_switch(&console, false).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (_, body) = console.get("/deployments", &cookie).await;
    assert_eq!(vec!["/deployments"], crate::support::current_tabs(&body));
}
