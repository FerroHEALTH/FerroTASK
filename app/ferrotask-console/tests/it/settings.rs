// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The settings pages: a refused change draws its field paths, a change is
//! proposed by one operator and approved by another, each with their own
//! token, and the first start names the operator role.

use ferrotask_operator_api::paths::REST;
use ferrotask_operator_api::settings::rights::Class;
use ferrotask_operator_api::settings::schema::{Retention, Roles};
use http::StatusCode;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Console, FIRST_TOKEN, SECOND_TOKEN, assert_no_error_body, bearer, problem};

/// The settings version every case starts from.
const VERSION: &str = "2";

/// The uid of the synthetic change request.
const REQUEST: &str = "7";

/// Mounts `GET /setting` with the retention group at its default and the
/// roles group naming `operator`, and `GET /change_request` with one open
/// change request to retention by `proposer`.
async fn mount_settings(console: &Console, operator: Option<&str>, proposer: &str) {
    let retention = serde_json::to_string(&Retention::default()).expect("the fixture serializes");
    let roles = serde_json::to_string(&Roles {
        operator: operator.map(str::to_owned),
        ..Roles::default()
    })
    .expect("the fixture serializes");
    let groups = format!(
        r#"[{{"group":"retention","version":{VERSION},"schema_version":1,"value":{retention}}},{{"group":"roles","version":1,"schema_version":1,"value":{roles}}}]"#
    );
    Mock::given(method("GET"))
        .and(path(format!("{REST}/setting")))
        .respond_with(ResponseTemplate::new(200).set_body_string(groups))
        .mount(&console.ferrotask)
        .await;
    let changes = format!(
        r#"[{{"uid":{REQUEST},"kind":"setting","group":"retention","replaces":{VERSION},"proposer":"{proposer}","value":{retention}}}]"#
    );
    Mock::given(method("GET"))
        .and(path(format!("{REST}/change_request")))
        .respond_with(ResponseTemplate::new(200).set_body_string(changes))
        .mount(&console.ferrotask)
        .await;
}

#[tokio::test]
async fn a_refused_change_draws_its_field_paths() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request")))
        .respond_with(problem(
            422,
            &["the period is under the floor default_days"],
        ))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let posted = r#"{"default_days":1,"periods":[],"floor_days":1095,"floor_assessment":null,"backup_horizon_days":30}"#;
    let (response, body) = console
        .post(
            "/settings/retention",
            &cookie,
            &[("version", VERSION), ("value", posted)],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("default_days"), "the field path is drawn");
    assert!(
        body.contains("the period is under the floor"),
        "the rule is drawn"
    );
    assert!(
        body.contains("&#34;default_days&#34;:1,"),
        "the posted value is kept"
    );
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_value_that_is_not_json_is_refused_at_the_console() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request")))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/settings/retention",
            &cookie,
            &[("version", VERSION), ("value", "{not json")],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("The value is not JSON."));
}

#[tokio::test]
async fn one_operator_proposes_and_another_approves() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request")))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .and(header("if-match", "\"retention::2\""))
        .and(body_string_contains("\"group\":\"retention\""))
        .respond_with(ResponseTemplate::new(201).set_body_string(format!(
            r#"{{"uid":{REQUEST},"kind":"setting","group":"retention","replaces":{VERSION},"proposer":"first-subject","value":{{}}}}"#
        )))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request/{REQUEST}/decision")))
        .and(header("authorization", bearer(SECOND_TOKEN).as_str()))
        .and(header("if-match", "\"7::proposed\""))
        .and(body_string_contains("\"state\":\"approved\""))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(r#"{"state":"approved","version":3}"#),
        )
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let first = console.sign_in("Operator One", FIRST_TOKEN).await;
    let second = console.sign_in("Operator Two", SECOND_TOKEN).await;
    let value = serde_json::to_string(&Retention {
        backup_horizon_days: 60,
        ..Retention::default()
    })
    .expect("the fixture serializes");
    let (proposed, _) = console
        .post(
            "/settings/retention",
            &first,
            &[("version", VERSION), ("value", &value)],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, proposed.status());
    assert_eq!(
        "/settings/retention?done=proposed",
        crate::support::header(&proposed, "location")
    );
    let (approved, _) = console
        .post(
            &format!("/change-requests/{REQUEST}/decision"),
            &second,
            &[("state", "approved")],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, approved.status());
    assert_eq!(
        "/settings/retention?done=approved",
        crate::support::header(&approved, "location")
    );
    let (page, body) = console
        .get("/settings/retention?done=approved", &second)
        .await;
    assert_eq!(StatusCode::OK, page.status());
    assert!(body.contains("The change is approved and took effect."));
}

#[tokio::test]
async fn the_proposer_approving_their_own_change_meets_the_forbidden_page() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request/{REQUEST}/decision")))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .respond_with(problem(403, &[]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let first = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &format!("/change-requests/{REQUEST}/decision"),
            &first,
            &[("state", "approved")],
        )
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_decision_naming_no_state_is_refused_at_the_console() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request/{REQUEST}/decision")))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let first = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            &format!("/change-requests/{REQUEST}/decision"),
            &first,
            &[("state", "maybe")],
        )
        .await;
    assert_eq!(StatusCode::BAD_REQUEST, response.status());
}

#[tokio::test]
async fn a_first_start_offers_to_name_the_operator_role() {
    let console = Console::start().await;
    mount_settings(&console, None, "first-subject").await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/settings", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(
        body.contains("First start"),
        "the first-start card is drawn"
    );
    assert!(body.contains("/settings/roles/operator"));
}

#[tokio::test]
async fn naming_the_operator_role_proposes_the_roles_group() {
    let console = Console::start().await;
    mount_settings(&console, None, "first-subject").await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request")))
        .and(header("if-match", "\"roles::1\""))
        .and(body_string_contains("\"operator\":\"synthetic-operator-claim\""))
        .respond_with(ResponseTemplate::new(201).set_body_string(
            r#"{"uid":8,"kind":"setting","group":"roles","replaces":1,"proposer":"first-subject","value":{}}"#,
        ))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            "/settings/roles/operator",
            &cookie,
            &[("claim", "synthetic-operator-claim")],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
}

#[tokio::test]
async fn a_first_start_with_no_claim_draws_the_failing_field() {
    let console = Console::start().await;
    mount_settings(&console, None, "first-subject").await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post("/settings/roles/operator", &cookie, &[("claim", " ")])
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Name the claim of the operator role."));
}

#[tokio::test]
async fn an_operational_change_takes_effect_at_once() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request")))
        .and(header("if-match", "\"retention::2\""))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let value = serde_json::to_string(&Retention::default()).expect("the fixture serializes");
    let (response, _) = console
        .post(
            "/settings/retention",
            &cookie,
            &[("version", VERSION), ("value", &value)],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/settings/retention?done=applied",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn a_proposal_against_an_older_version_is_answered_as_stale() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request")))
        .respond_with(problem(412, &[]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let value = serde_json::to_string(&Retention::default()).expect("the fixture serializes");
    let (response, _) = console
        .post(
            "/settings/retention",
            &cookie,
            &[("version", VERSION), ("value", &value)],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/settings/retention?done=stale",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn the_second_person_refuses_a_change_request() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/change_request/{REQUEST}/decision")))
        .and(header("authorization", bearer(SECOND_TOKEN).as_str()))
        .and(body_string_contains("\"state\":\"refused\""))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"state":"refused"}"#))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let second = console.sign_in("Operator Two", SECOND_TOKEN).await;
    let (response, _) = console
        .post(
            &format!("/change-requests/{REQUEST}/decision"),
            &second,
            &[("state", "refused")],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/settings/retention?done=refused",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn the_proposer_withdraws_a_change_request() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    Mock::given(method("DELETE"))
        .and(path(format!("{REST}/change_request/{REQUEST}")))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .and(header("if-match", "\"7::proposed\""))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let first = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(&format!("/change-requests/{REQUEST}/withdraw"), &first, &[])
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/settings/retention?done=withdrawn",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn a_withdrawal_by_another_person_meets_the_forbidden_page() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    Mock::given(method("DELETE"))
        .and(path(format!("{REST}/change_request/{REQUEST}")))
        .respond_with(problem(403, &[]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let second = console.sign_in("Operator Two", SECOND_TOKEN).await;
    let (response, body) = console
        .post(
            &format!("/change-requests/{REQUEST}/withdraw"),
            &second,
            &[],
        )
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert_no_error_body(&body);
}

#[tokio::test]
async fn the_overview_says_who_may_change_what() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/settings", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    for drawn in [
        "Who may change what",
        "At once, by one administrator",
        "When a second administrator approves",
        "When a clinical approver or a second administrator approves",
        "When the privacy officer approves",
        "Nobody approves a change they proposed.",
    ] {
        assert!(body.contains(drawn), "{drawn} is drawn");
    }
}

#[tokio::test]
async fn the_overview_names_each_class_of_change() {
    let console = Console::start().await;
    mount_settings(&console, Some("synthetic-operator"), "first-subject").await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/settings", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    for class in Class::ALL {
        let (name, holds) = match class {
            Class::SafeDirection => (
                "At once, by one administrator or clinical approver",
                "Turning unattended_clinical off, or removing a trusted client",
            ),
            Class::Operational => ("At once, by one administrator", "journal, limits, worklist"),
            Class::Security => (
                "When a second administrator approves",
                "cds_clients when it adds a client",
            ),
            Class::ClinicalSafety => (
                "When a clinical approver or a second administrator approves",
                "terminology, the time zone and automation.",
            ),
            Class::UnattendedOn => (
                "When a clinical approver approves",
                "Turning unattended_clinical on.",
            ),
            Class::Privacy => (
                "When the privacy officer approves",
                "retention and decision_record.",
            ),
        };
        assert!(body.contains(name), "{class:?} says how it takes effect");
        assert!(body.contains(holds), "{class:?} says what it holds");
    }
}
