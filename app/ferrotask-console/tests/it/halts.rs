// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halts page: the switches, a halt set and lifted with its reason,
//! and the held commit points shown with the way to their decision.

use ferrotask_operator_api::halt::{Halts, HeldCommit};
use ferrotask_operator_api::paths::REST;
use http::StatusCode;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Console, FIRST_TOKEN, bearer, marked_entries};

/// The id of the synthetic held commit point.
pub(crate) const COMMIT: &str = "5b0e1c7a-0000-4000-8000-00000000d001";

/// The halts in force: the global halt and one held point.
pub(crate) fn halts() -> Halts {
    Halts {
        global: true,
        safe_mode: false,
        artefacts: vec![String::from("synthetic.decision_module.v1")],
        held_commits: vec![HeldCommit {
            commit_id: String::from(COMMIT),
            artefact: String::from("synthetic.work_plan.v1"),
            template_id: String::from("synthetic.template.v1"),
            cdr_status: Some(503),
            refusal_class: Some(String::from("unavailable")),
            request_id: Some(String::from("synthetic-request-1")),
        }],
    }
}

/// Mounts `GET /halt` answering [`halts`].
pub(crate) async fn mount_halts(console: &Console) {
    Mock::given(method("GET"))
        .and(path(format!("{REST}/halt")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(serde_json::to_string(&halts()).expect("the fixture serializes")),
        )
        .mount(&console.ferrotask)
        .await;
}

#[tokio::test]
async fn the_page_draws_the_switches_and_the_held_points() {
    let console = Console::start().await;
    mount_halts(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/halts", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("Lift the global halt"));
    assert!(body.contains("synthetic.decision_module.v1"));
    assert!(body.contains("503"), "the CDR status is drawn");
    assert!(body.contains("unavailable"), "the refusal class is drawn");
    assert!(
        body.contains("synthetic-request-1"),
        "the request id is drawn"
    );
}

#[tokio::test]
async fn lifting_a_halt_records_its_reason() {
    let console = Console::start().await;
    mount_halts(&console).await;
    Mock::given(method("DELETE"))
        .and(path(format!("{REST}/halt/global")))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .and(header("if-match", "\"global::on\""))
        .and(header(
            "openehr-audit-details",
            "description.value=\"synthetic maintenance over\"",
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            "/halts/lift",
            &cookie,
            &[("id", "global"), ("reason", "synthetic maintenance over")],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/halts?done=lifted",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn a_reason_the_audit_details_cannot_carry_is_refused() {
    let console = Console::start().await;
    mount_halts(&console).await;
    Mock::given(method("DELETE"))
        .and(path(format!("{REST}/halt/global")))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/halts/lift",
            &cookie,
            &[("id", "global"), ("reason", "a \"quoted\" reason")],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("with no double quote"));
}

#[tokio::test]
async fn setting_a_halt_without_a_reason_is_refused() {
    let console = Console::start().await;
    mount_halts(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/halt")))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.post("/halts/set", &cookie, &[("reason", "")]).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Give a reason."));
}

#[tokio::test]
async fn setting_an_artefact_halt_names_its_declared_id() {
    let console = Console::start().await;
    mount_halts(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/halt")))
        .and(body_string_contains(
            "\"definition\":\"synthetic.work_plan.v1\"",
        ))
        .and(body_string_contains("\"reason\":\"synthetic reason\""))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            "/halts/set",
            &cookie,
            &[
                ("scope", "artefact"),
                ("definition", "synthetic.work_plan.v1"),
                ("reason", "synthetic reason"),
            ],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/halts?done=halted",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn a_refused_halt_draws_its_page_under_halts_in_the_navigation() {
    let console = Console::start().await;
    mount_halts(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.post("/halts/set", &cookie, &[("reason", "")]).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert_eq!(vec!["/halts"], marked_entries(&body));
}

#[tokio::test]
async fn the_page_offers_the_halt_dialog_and_marks_its_own_tab() {
    let console = Console::start().await;
    mount_halts(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (_, body) = console.get("/halts", &cookie).await;
    assert!(
        body.contains("commandfor=\"halt-dialog\""),
        "the primary action opens the dialog"
    );
    assert!(body.contains("<dialog id=\"halt-dialog\""));
    assert!(!body.contains("data-fui-open"), "the dialog is closed");
    assert!(
        body.contains("form=\"halt-form\""),
        "the confirm submits the dialog's form"
    );
    assert_eq!(vec!["/halts"], crate::support::current_tabs(&body));
}

#[tokio::test]
async fn the_global_halt_names_no_artefact() {
    let console = Console::start().await;
    mount_halts(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/halt")))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .and(wiremock::matchers::body_string(
            r#"{"reason":"synthetic incident"}"#,
        ))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            "/halts/set",
            &cookie,
            &[
                ("scope", "global"),
                ("definition", "synthetic.work_plan.v1"),
                ("reason", "synthetic incident"),
            ],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        "/halts?done=halted",
        crate::support::header(&response, "location")
    );
}

#[tokio::test]
async fn an_artefact_halt_without_its_declared_id_opens_the_dialog_again() {
    let console = Console::start().await;
    mount_halts(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/halt")))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/halts/set",
            &cookie,
            &[
                ("scope", "artefact"),
                ("definition", " "),
                ("reason", "synthetic reason"),
            ],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Give the declared id of the artefact to halt."));
    assert!(body.contains("data-fui-open"), "the dialog is drawn open");
    assert!(
        body.contains("value=\"synthetic reason\""),
        "the posted reason is kept"
    );
    assert!(
        body.contains("id=\"scope-artefact\" name=\"scope\" value=\"artefact\" checked"),
        "the posted scope is kept"
    );
}

#[tokio::test]
async fn a_halt_that_names_no_scope_is_refused() {
    let console = Console::start().await;
    mount_halts(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/halt")))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/halts/set",
            &cookie,
            &[("definition", "synthetic.work_plan.v1"), ("reason", "why")],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Choose what to halt."));
}

#[tokio::test]
async fn a_halt_of_an_unknown_artefact_keeps_its_declared_id_in_the_open_dialog() {
    let console = Console::start().await;
    mount_halts(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{REST}/halt")))
        .respond_with(crate::support::problem(404, &[]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            "/halts/set",
            &cookie,
            &[
                ("scope", "artefact"),
                ("definition", "synthetic.unknown.v1"),
                ("reason", "why"),
            ],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("No artefact has this declared id."));
    assert!(body.contains("value=\"synthetic.unknown.v1\""));
    assert!(body.contains("data-fui-open"));
    crate::support::assert_no_error_body(&body);
}

#[tokio::test]
async fn a_refused_lift_names_its_field_on_the_page_with_the_dialog_closed() {
    let console = Console::start().await;
    mount_halts(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post("/halts/lift", &cookie, &[("id", "global"), ("reason", "")])
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("The change was not made."));
    assert!(!body.contains("data-fui-open"));
}
