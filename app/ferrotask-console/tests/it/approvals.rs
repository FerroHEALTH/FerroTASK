// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The approval, the grants and their withdrawal in the definitions area
//! (docs/architecture.md sections 10.2, 11.1 and 12): each posted as a row
//! of the artefact's approval records, the second-person rule held by the
//! server and its refusal drawn with its code.

use ferrotask_operator_api::artefact::{ApprovalRecord, ApprovalState, Grant};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use http::StatusCode;
use wiremock::matchers::{body_json_string, header, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::lifecycle::{Fixture, location};
use crate::support::{Console, FIRST_TOKEN, assert_no_error_body, bearer, coded_problem};

/// The free-text reason of the synthetic grant, which no page shows.
const GRANT_REASON: &str = "synthetic grant reason text";

/// A synthetic grant row `uid` in `state`, withdrawing `withdraws`.
fn grant(uid: &str, state: &str, withdraws: Option<&str>) -> Grant {
    Grant {
        uid: uid.to_owned(),
        artefact: String::from(crate::lifecycle::HASH),
        state: state.to_owned(),
        withdraws: withdraws.map(str::to_owned),
        outputs: vec![String::from("synthetic_score")],
        tasks: Vec::new(),
        approver: String::from("synthetic-approver"),
        at: String::from("2026-12-01T11:00:00Z"),
        reason: String::from(GRANT_REASON),
        risk_reference: String::from("RISK-1"),
        art22: String::from("law"),
        art9: String::from("substantial_public_interest"),
        measures_reference: String::from("M-1"),
        assessment_reference: String::from("A-1"),
        templates: Vec::new(),
    }
}

/// An approved module with one grant in force and one withdrawn.
fn approved() -> Fixture {
    let mut artefact = Fixture::module("1.0.0", "published", ApprovalState::Approved);
    artefact.records = vec![
        ApprovalRecord::Grant(grant("grant-1", "enabled", None)),
        ApprovalRecord::Grant(grant("grant-2", "enabled", None)),
        ApprovalRecord::Withdrawal(grant("grant-3", "withdrawn", Some("grant-1"))),
    ];
    artefact
}

/// A draft module awaiting approval.
fn draft() -> Fixture {
    Fixture::module("1.0.0-rc.1", "release_candidate", ApprovalState::Draft)
}

/// The fields of an approval that confirms every class of the report.
const APPROVAL: [(&str, &str); 5] = [
    ("confirmed", "output:synthetic_score"),
    ("confirmed", "output:synthetic_order"),
    ("confirmed", "operation:synthetic_service/notify"),
    ("reason", "synthetic approval reason"),
    ("risk_reference", "RISK-7"),
];

#[tokio::test]
async fn a_draft_offers_its_approval_with_each_class_to_confirm() {
    let console = Console::start().await;
    let artefact = draft();
    artefact.mount(&console).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console.get(&artefact.tab("approvals"), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("Approve this version"));
    assert!(body.contains("synthetic_score: score"));
    assert!(body.contains("synthetic_order: order"));
    assert!(body.contains("synthetic_service/notify: logistics"));
    assert!(
        !body.contains("Record an automation grant"),
        "a draft is not granted"
    );
}

#[tokio::test]
async fn an_approval_confirms_every_class_the_report_names() {
    let console = Console::start().await;
    let artefact = draft();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .and(body_json_string(
            r#"{"_type":"APPROVAL","outputs":{"synthetic_score":"score","synthetic_order":"order"},"operations":[{"service":"synthetic_service","operation":"notify","class":"logistics"}],"reason":"synthetic approval reason","risk_reference":"RISK-7"}"#,
        ))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, _) = console
        .post(&artefact.change("approval"), &cookie, &APPROVAL)
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("{}?done=recorded", artefact.tab("approvals")),
        location(&response)
    );
}

#[tokio::test]
async fn an_approval_that_leaves_a_class_unconfirmed_is_refused_before_the_server() {
    let console = Console::start().await;
    let artefact = draft();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("approval"),
            &cookie,
            &[
                ("confirmed", "output:synthetic_score"),
                ("reason", "synthetic approval reason"),
                ("risk_reference", "RISK-7"),
            ],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Confirm the class of every output and operation."));
    assert!(body.contains("RISK-7"), "the posted reference is kept");
}

#[tokio::test]
async fn the_author_of_an_artefact_cannot_approve_it() {
    let console = Console::start().await;
    let artefact = draft();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .respond_with(coded_problem(409, &["P-STATE"]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Synthetic Author", FIRST_TOKEN).await;
    let (response, body) = console
        .post(&artefact.change("approval"), &cookie, &APPROVAL)
        .await;
    assert_eq!(StatusCode::CONFLICT, response.status());
    assert!(body.contains("P-STATE"), "the refusal's code is drawn");
    assert!(body.contains("The approval is refused."));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn an_approval_by_a_person_without_the_clinical_approver_role_is_the_forbidden_page() {
    let console = Console::start().await;
    let artefact = draft();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .respond_with(coded_problem(403, &["P-FORBIDDEN"]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(&artefact.change("approval"), &cookie, &APPROVAL)
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert!(body.contains("You may not see this page"));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn an_approved_module_offers_its_grant_and_the_withdrawal_of_each_grant_in_force() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    let (response, body) = console.get(&artefact.tab("automation"), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("Record an automation grant"));
    assert!(
        body.contains("value=\"synthetic_score\""),
        "the score output is offered"
    );
    assert!(
        !body.contains("value=\"synthetic_order\""),
        "an order is never granted"
    );
    assert!(
        body.contains("value=\"grant-2\""),
        "the grant in force is withdrawn by its row"
    );
    assert!(
        !body.contains("value=\"grant-1\""),
        "a withdrawn grant is not offered"
    );
    assert!(
        !body.contains(GRANT_REASON),
        "a reason a person wrote is not drawn"
    );
    let (response, body) = console.get(&artefact.tab("approvals"), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(
        !body.contains("Approve this version"),
        "an approved artefact is not approved again"
    );
    assert!(
        !body.contains(GRANT_REASON),
        "a reason a person wrote is not drawn"
    );
}

#[tokio::test]
async fn a_retired_artefact_offers_no_approval_or_grant() {
    let console = Console::start().await;
    let artefact = Fixture::module("1.0.0", "deprecated", ApprovalState::Retired);
    artefact.mount(&console).await;
    let cookie = console.sign_in("Approver One", FIRST_TOKEN).await;
    for page in [
        artefact.page(),
        artefact.tab("approvals"),
        artefact.tab("automation"),
    ] {
        let (response, body) = console.get(&page, &cookie).await;
        assert_eq!(StatusCode::OK, response.status(), "{page}");
        assert!(!body.contains("Approve this version"), "{page}");
        assert!(!body.contains("Record an automation grant"), "{page}");
    }
}

/// The body of a grant with the whole basis, its `OUTPUTS` and `TASKS` to fill.
const GRANT_BODY: &str = r#"{"_type":"AUTOMATION_GRANT","outputs":OUTPUTS,"tasks":TASKS,"reason":"synthetic grant reason","risk_reference":"RISK-8","basis":{"art22":"law","art9":"substantial_public_interest","measures_reference":"M-7","assessment_reference":"A-7"}}"#;

/// The fields of a grant on the score output with its whole basis.
const GRANT: [(&str, &str); 7] = [
    ("covered", "synthetic_score"),
    ("art22", "law"),
    ("art9", "substantial_public_interest"),
    ("measures_reference", "M-7"),
    ("assessment_reference", "A-7"),
    ("reason", "synthetic grant reason"),
    ("risk_reference", "RISK-8"),
];

#[tokio::test]
async fn a_grant_records_its_outputs_and_the_controller_s_basis() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .and(body_json_string(
            GRANT_BODY
                .replace("OUTPUTS", r#"["synthetic_score"]"#)
                .replace("TASKS", "[]"),
        ))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver Two", FIRST_TOKEN).await;
    let (response, _) = console
        .post(&artefact.change("grant"), &cookie, &GRANT)
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("{}?done=granted", artefact.tab("automation")),
        location(&response)
    );
}

#[tokio::test]
async fn a_grant_on_a_work_plan_names_its_plan_items() {
    let console = Console::start().await;
    let mut artefact = approved();
    artefact.kind = ArtefactKind::Tp;
    artefact.records = Vec::new();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .and(body_json_string(
            GRANT_BODY
                .replace("OUTPUTS", "[]")
                .replace("TASKS", r#"["synthetic_task_a","synthetic_task_b"]"#),
        ))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver Two", FIRST_TOKEN).await;
    let mut fields = GRANT.to_vec();
    fields[0] = ("tasks", "synthetic_task_a, synthetic_task_b");
    let (response, _) = console
        .post(&artefact.change("grant"), &cookie, &fields)
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
}

#[tokio::test]
async fn a_grant_the_policy_refuses_is_shown_with_its_code() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .respond_with(coded_problem(422, &["P-POLICY"]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver Two", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("grant"),
            &cookie,
            &[
                ("covered", "synthetic_score"),
                ("reason", "synthetic grant reason"),
                ("risk_reference", "RISK-8"),
            ],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("P-POLICY"), "the refusal's code is drawn");
    assert!(body.contains("The grant is refused."));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_grant_by_an_author_of_the_artefact_is_refused_with_its_code() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .respond_with(coded_problem(422, &["P-POLICY"]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Synthetic Author", FIRST_TOKEN).await;
    let (response, body) = console
        .post(&artefact.change("grant"), &cookie, &GRANT)
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("P-POLICY"));
    assert!(body.contains("value=\"M-7\""), "the posted basis is kept");
}

#[tokio::test]
async fn a_grant_that_covers_nothing_is_refused_before_the_server() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver Two", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("grant"),
            &cookie,
            &[("reason", "synthetic"), ("risk_reference", "RISK-8")],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Name at least one output or plan item the grant covers."));
}

#[tokio::test]
async fn a_ground_no_list_offers_is_refused_before_the_server() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver Two", FIRST_TOKEN).await;
    let mut fields = GRANT.to_vec();
    fields[1] = ("art22", "legitimate_interest");
    let (response, body) = console
        .post(&artefact.change("grant"), &cookie, &fields)
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Choose a ground from the list."));
}

#[tokio::test]
async fn withdrawing_a_grant_names_the_tag_of_the_grant_in_force() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .and(header("if-match", "\"grant-2::enabled\""))
        .and(body_json_string(
            r#"{"_type":"GRANT_WITHDRAWAL","grant":"grant-2","reason":"synthetic withdrawal reason"}"#,
        ))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver Two", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            &artefact.change("withdrawal"),
            &cookie,
            &[
                ("grant", "grant-2"),
                ("reason", "synthetic withdrawal reason"),
            ],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("{}?done=ungranted", artefact.tab("automation")),
        location(&response)
    );
}

#[tokio::test]
async fn a_withdrawal_without_a_reason_is_refused_before_the_server() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver Two", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("withdrawal"),
            &cookie,
            &[("grant", "grant-2"), ("reason", " ")],
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, response.status());
    assert!(body.contains("Give a reason."));
}

#[tokio::test]
async fn a_withdrawal_by_a_person_without_the_role_is_the_forbidden_page() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .respond_with(coded_problem(403, &["P-FORBIDDEN"]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Author One", FIRST_TOKEN).await;
    let (response, body) = console
        .post(
            &artefact.change("withdrawal"),
            &cookie,
            &[
                ("grant", "grant-2"),
                ("reason", "synthetic withdrawal reason"),
            ],
        )
        .await;
    assert_eq!(StatusCode::FORBIDDEN, response.status());
    assert!(body.contains("You may not see this page"));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn a_withdrawal_of_a_grant_no_longer_in_force_answers_the_stale_flash() {
    let console = Console::start().await;
    let artefact = approved();
    artefact.mount(&console).await;
    Mock::given(method("POST"))
        .and(path(format!("{}/approval", artefact.route())))
        .respond_with(coded_problem(412, &["P-STALE"]))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Approver Two", FIRST_TOKEN).await;
    let (response, _) = console
        .post(
            &artefact.change("withdrawal"),
            &cookie,
            &[
                ("grant", "grant-2"),
                ("reason", "synthetic withdrawal reason"),
            ],
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    assert_eq!(
        format!("{}?done=stale", artefact.tab("automation")),
        location(&response)
    );
}
