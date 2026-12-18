// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The retirement of an artefact in the definitions area
//! (docs/architecture.md sections 11.1, 12 and 25.10): posted with its
//! reason and risk reference to `POST /definition/{id}/retirement`, the
//! retired artefact still readable and offering no move, approval or grant,
//! and every refusal drawn with its code and the posted fields kept.

use ferrotask_operator_api::artefact::{ApprovalRecord, ApprovalState};
use http::StatusCode;
use wiremock::matchers::{body_json_string, header, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::lifecycle::{Fixture, location};
use crate::support::{Console, FIRST_TOKEN, assert_no_error_body, bearer, coded_problem};

/// The synthetic reason a retirement records.
const REASON: &str = "synthetic retirement reason";

/// The synthetic risk assessment reference a retirement records.
const RISK: &str = "RISK-RETIRE-4";

/// The fields of a retirement that records both.
const RETIREMENT: [(&str, &str); 2] = [
    ("retirement_reason", REASON),
    ("retirement_risk_reference", RISK),
];

/// A published, approved module.
fn approved() -> Fixture {
    Fixture::module("1.0.0", "published", ApprovalState::Approved)
}

/// A published module that is retired, with its retirement row.
fn retired() -> Fixture {
    let mut artefact = Fixture::module("1.0.0", "published", ApprovalState::Retired);
    artefact.records = vec![ApprovalRecord::Approval(
        ferrotask_operator_api::artefact::Approval {
            uid: String::from("2"),
            artefact: String::from(crate::lifecycle::HASH),
            state: String::from("retired"),
            approver: String::from("synthetic-approver"),
            role: String::from("clinical_approver"),
            at: String::from("2026-12-02T10:00:00Z"),
            reason: String::from(REASON),
            risk_reference: String::from(RISK),
            action_classes: std::collections::BTreeMap::new(),
            templates: Vec::new(),
        },
    )];
    artefact
}

/// Mounts the server's answer `answer` to the retirement of `artefact`,
/// expected `times` times.
async fn retirement(console: &Console, artefact: &Fixture, answer: ResponseTemplate, times: u64) {
    Mock::given(method("POST"))
        .and(path(format!("{}/retirement", artefact.route())))
        .respond_with(answer)
        .expect(times)
        .mount(&console.ferrotask)
        .await;
}

/// Asserts that `body` draws the refusal `code` with both posted fields.
fn assert_refused_with_fields(body: &str, code: &str) {
    assert!(body.contains(code), "the refusal's code is drawn");
    assert!(body.contains("The retirement is refused."));
    assert!(body.contains(REASON), "the posted reason is kept");
    assert!(body.contains(RISK), "the posted risk reference is kept");
    assert_no_error_body(body);
}

#[tokio::test]
async fn an_approved_artefact_offers_its_retirement() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console.get(&artefact.tab("approvals"), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("Retire this version"));
    assert!(body.contains(&format!("action=\"{}\"", artefact.change("retirement"))));
    assert!(body.contains("name=\"retirement_reason\""));
    assert!(body.contains("name=\"retirement_risk_reference\""));
}

#[tokio::test]
async fn a_draft_offers_no_retirement() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft);
    artefact.mount(&console).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (_, body) = console.get(&artefact.tab("approvals"), &cookie).await;
    assert!(
        !body.contains("Retire this version"),
        "only an approved artefact is retired"
    );
}

#[tokio::test]
async fn a_retirement_posts_its_reason_and_risk_reference() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/retirement", artefact.route())))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .and(header("prefer", "return=minimal"))
        .and(body_json_string(format!(
            r#"{{"reason":"{REASON}","risk_reference":"{RISK}"}}"#
        )))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(&artefact.change("retirement"), &cookie, &RETIREMENT)
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("{}?done=retired", artefact.tab("approvals")),
        location(&response)
    );
}

#[tokio::test]
async fn a_retired_artefact_stays_readable_and_says_it_is_retired() {
    let console = Console::start().await;
    let artefact = retired();
    artefact.mount(&console).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console
        .get(
            &format!("{}?done=retired", artefact.tab("approvals")),
            &cookie,
        )
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("The artefact is retired. It stays readable."));
    assert!(body.contains("This version is retired."));
    assert!(
        body.contains(">retired<"),
        "the retirement row is drawn with its state"
    );
    let (response, body) = console.get(&artefact.page(), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains(crate::lifecycle::HASH), "the digest is drawn");
}

#[tokio::test]
async fn a_retired_artefact_offers_no_move_approval_or_grant() {
    let console = Console::start().await;
    let artefact = retired();
    artefact.mount(&console).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    for page in [
        artefact.page(),
        artefact.tab("approvals"),
        artefact.tab("automation"),
        artefact.tab("history"),
    ] {
        let (_, body) = console.get(&page, &cookie).await;
        for offered in [
            "Deprecate this version",
            "Reject this version",
            "Load as release candidate",
            "Load as development version",
            "Load the published version",
            "Approve this version",
            "Record an automation grant",
            "Withdraw the grant",
            "Retire this version",
        ] {
            assert!(
                !body.contains(offered),
                "a retired artefact offers {offered}"
            );
        }
        for route in [
            "lifecycle",
            "version",
            "publication",
            "approval",
            "grant",
            "withdrawal",
            "retirement",
        ] {
            assert!(
                !body.contains(&format!("action=\"{}\"", artefact.change(route))),
                "a retired artefact posts to {route}"
            );
        }
    }
}

#[tokio::test]
async fn a_retirement_with_no_reason_is_refused_before_the_server() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    retirement(&console, &artefact, ResponseTemplate::new(201), 0).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("retirement"),
            &cookie,
            &[
                ("retirement_reason", "  "),
                ("retirement_risk_reference", RISK),
            ],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains(RISK), "the posted risk reference is kept");
}

#[tokio::test]
async fn a_retirement_with_no_risk_reference_is_refused_before_the_server() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    retirement(&console, &artefact, ResponseTemplate::new(201), 0).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("retirement"),
            &cookie,
            &[("retirement_reason", REASON)],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Give the risk assessment reference."));
    assert!(body.contains(REASON), "the posted reason is kept");
}

#[tokio::test]
async fn a_retirement_by_a_person_without_the_role_is_drawn_with_its_code() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    retirement(&console, &artefact, coded_problem(403, &["P-FORBIDDEN"]), 1).await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(&artefact.change("retirement"), &cookie, &RETIREMENT)
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert_refused_with_fields(&body, "P-FORBIDDEN");
}

#[tokio::test]
async fn a_retirement_of_an_artefact_retired_already_is_drawn_with_its_code() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    retirement(&console, &artefact, coded_problem(409, &["P-STATE"]), 1).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(&artefact.change("retirement"), &cookie, &RETIREMENT)
        .await;
    assert_eq!(StatusCode::CONFLICT, response.status());
    assert_refused_with_fields(&body, "P-STATE");
}

#[tokio::test]
async fn a_retirement_by_an_author_of_the_artefact_is_drawn_with_its_code() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    retirement(&console, &artefact, coded_problem(409, &["P-STATE"]), 1).await;
    let cookie = console.sign_in("Synthetic Author", FIRST_TOKEN).await;
    let (response, body) = console
        .post(&artefact.change("retirement"), &cookie, &RETIREMENT)
        .await;
    assert_eq!(StatusCode::CONFLICT, response.status());
    assert_refused_with_fields(&body, "P-STATE");
}

#[tokio::test]
async fn a_retirement_at_a_stale_tag_is_drawn_with_its_code() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    retirement(&console, &artefact, coded_problem(412, &["P-STALE"]), 1).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(&artefact.change("retirement"), &cookie, &RETIREMENT)
        .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, response.status());
    assert_refused_with_fields(&body, "P-STALE");
}

#[tokio::test]
async fn a_retirement_the_server_cannot_store_is_the_refusal_page() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    retirement(
        &console,
        &artefact,
        coded_problem(503, &["P-UNAVAILABLE"]),
        1,
    )
    .await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(&artefact.change("retirement"), &cookie, &RETIREMENT)
        .await;
    assert_ne!(
        StatusCode::SEE_OTHER,
        response.status(),
        "nothing is retired"
    );
    assert!(!body.contains("The artefact is retired."));
    assert_no_error_body(&body);
}
