// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The definitions area (docs/architecture.md section 12): the artefacts
//! with their state, hash, authors, approvals, grants and load report,
//! each read with the person's own token at the REST API's `/definition`
//! addresses, reached by an author without the operator role, and reading
//! no instance, so no view writes an access record (section 11.5).

use std::collections::BTreeMap;

use ferrohealth_ui::serve::PREFIX;
use ferrotask_operator_api::artefact::{
    Approval, ApprovalRecord, ApprovalState, Artefact, Grant, Handled, Handling, LoadReport,
};
use ferrotask_operator_api::paths::{OPERATOR, REST};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use http::StatusCode;
use wiremock::matchers::{header, method, path, path_regex, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::authoring::{AUTHOR, AUTHORED, PLAN_ID, mount_dry_run, mount_load, plan_post};
use crate::authoring_kinds::mount_artefact;
use crate::governance::json;
use crate::lifecycle::encoded;
use crate::support::{Console, FIRST_TOKEN, SECOND_TOKEN, assert_no_error_body, bearer, problem};

/// The declared id of the synthetic decision module.
pub(crate) const MODULE: &str = "synthetic.decision_module.v1";

/// The free-text reason of the synthetic approval, which no page shows.
pub(crate) const REASON: &str = "synthetic approval reason text";

/// The synthetic artefact, its approval records and its load report.
fn artefact_fixtures() -> (Artefact, Vec<ApprovalRecord>, LoadReport) {
    let artefact = Artefact {
        content_hash: String::from("ab12"),
        kind: ArtefactKind::Cds,
        declared_id: String::from(MODULE),
        version_label: String::from("1.0.0"),
        authors: vec![String::from("Synthetic Author")],
        approval_state: ApprovalState::Approved,
        uploaded_at: String::from("2026-12-01T09:00:00Z"),
    };
    let records = vec![
        ApprovalRecord::Approval(Approval {
            uid: String::from("1"),
            artefact: String::from("ab12"),
            state: String::from("approved"),
            approver: String::from("synthetic-approver"),
            role: String::from("clinical_approver"),
            at: String::from("2026-12-01T10:00:00Z"),
            reason: String::from(REASON),
            risk_reference: String::from("RISK-1"),
            action_classes: BTreeMap::new(),
            templates: Vec::new(),
        }),
        ApprovalRecord::Grant(Grant {
            uid: String::from("2"),
            artefact: String::from("ab12"),
            state: String::from("granted"),
            withdraws: None,
            outputs: vec![String::from("synthetic_output")],
            tasks: Vec::new(),
            approver: String::from("synthetic-approver"),
            at: String::from("2026-12-01T11:00:00Z"),
            reason: String::from(REASON),
            risk_reference: String::from("RISK-2"),
            art22: String::from("synthetic"),
            art9: String::from("synthetic"),
            measures_reference: String::from("M-1"),
            assessment_reference: String::from("A-1"),
            templates: Vec::new(),
        }),
    ];
    let report = LoadReport {
        outputs: vec![Handled {
            path: String::from("/outputs/0"),
            output: Some(String::from("synthetic_output")),
            class: Some(String::from("order")),
            operation: None,
            handling: Handling::Grantable,
        }],
        dispatches: Vec::new(),
        a2b: vec![String::from("synthetic_output")],
        refusals: Vec::new(),
        moves: Vec::new(),
    };
    (artefact, records, report)
}

/// Mounts every read of the definitions pages, answered to `token` alone.
pub(crate) async fn mount_definitions(console: &Console, token: &str) {
    let (artefact, records, report) = artefact_fixtures();
    let bodies = [
        (format!("{REST}/definition"), json(&vec![artefact])),
        (
            format!("{REST}/definition/{MODULE}/approval"),
            json(&records),
        ),
        (format!("{REST}/definition/{MODULE}"), json(&report)),
    ];
    for (route, body) in bodies {
        Mock::given(method("GET"))
            .and(path(route))
            .and(header("authorization", bearer(token).as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&console.ferrotask)
            .await;
    }
}

/// The pages of the definitions area.
pub(crate) fn pages() -> [String; 5] {
    [
        String::from("/definitions"),
        format!("/definitions/{MODULE}"),
        format!("/definitions/{MODULE}/approvals"),
        format!("/definitions/{MODULE}/automation"),
        format!("/definitions/{MODULE}/history"),
    ]
}

#[tokio::test]
async fn the_definitions_page_lists_each_artefact_with_its_state() {
    let console = Console::start().await;
    mount_definitions(&console, FIRST_TOKEN).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/definitions", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains(MODULE));
    assert!(body.contains("Approved"));
    assert!(body.contains(&format!("/definitions/{MODULE}")));
}

#[tokio::test]
async fn the_definitions_page_lede_names_every_kind_it_lists() {
    let console = Console::start().await;
    mount_definitions(&console, FIRST_TOKEN).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/definitions", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(
        body.contains(
            "The work plan definitions, task definitions and decision modules your grant covers"
        ),
        "the lede names work plans, task definitions and decision modules"
    );
}

#[tokio::test]
async fn an_artefact_draws_its_approvals_grants_and_load_report() {
    let console = Console::start().await;
    mount_definitions(&console, FIRST_TOKEN).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .get(&format!("/definitions/{MODULE}/approvals"), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("synthetic-approver"), "the approver is drawn");
    assert!(body.contains("Automation grant"), "the grant is drawn");
    assert!(
        !body.contains(REASON),
        "a reason a person wrote is not drawn"
    );
    let (response, body) = console
        .get(&format!("/definitions/{MODULE}/automation"), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("Grantable"), "the handling is drawn");
    assert!(
        !body.contains(REASON),
        "a reason a person wrote is not drawn"
    );
}

#[tokio::test]
async fn an_approval_covers_the_action_classes_it_confirms() {
    let console = Console::start().await;
    let (_, mut records, report) = artefact_fixtures();
    let classes = BTreeMap::from([
        (String::from("synthetic_score"), String::from("score")),
        (String::from("synthetic_order"), String::from("order")),
    ]);
    for record in &mut records {
        if let ApprovalRecord::Approval(approval) = record {
            approval.action_classes.clone_from(&classes);
            approval.templates = vec![String::from("synthetic-template-hash")];
        }
    }
    for (route, body) in [
        (
            format!("{REST}/definition/{MODULE}/approval"),
            json(&records),
        ),
        (format!("{REST}/definition/{MODULE}"), json(&report)),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&console.ferrotask)
            .await;
    }
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .get(&format!("/definitions/{MODULE}/approvals"), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(
        body.contains("synthetic_order: order, synthetic_score: score"),
        "the approval's row names both classes it confirms"
    );
}

#[tokio::test]
async fn a_refused_load_report_draws_each_refusal() {
    let console = Console::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{MODULE}/approval")))
        .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition/{MODULE}")))
        .and(query_param("view", "load_report"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"outputs":[],"dispatches":[],"a2b":[],"refusals":["/outputs/0 synthetic refusal"],"moves":[]}"#,
        ))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .get(&format!("/definitions/{MODULE}/automation"), &cookie)
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("/outputs/0 synthetic refusal"));
}

#[tokio::test]
async fn the_artefact_pages_live_in_the_definitions_area_alone() {
    let console = Console::start().await;
    mount_definitions(&console, FIRST_TOKEN).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/definitions", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    let group = body.find("Definitions").expect("the definitions group");
    let entry = body
        .find("href=\"/definitions\"")
        .expect("the artefacts entry");
    let run = body.find("nav-run").expect("the operations groups");
    assert!(
        group < entry && entry < run,
        "the artefacts entry is in the definitions group, before the operations area"
    );
    for gone in [String::from("/artefacts"), format!("/artefacts/{MODULE}")] {
        let (response, _) = console.get(&gone, &cookie).await;
        assert_eq!(
            StatusCode::NOT_FOUND,
            response.status(),
            "{gone} is no page of the operations area"
        );
    }
}

/// Mounts a server that refuses every operator route to any token, as it
/// refuses a person without the operator role (section 11.5).
async fn refuse_the_operator_routes(console: &Console) {
    Mock::given(path_regex(format!("^{OPERATOR}/")))
        .respond_with(problem(403, &["synthetic-rule synthetic.path"]))
        .mount(&console.ferrotask)
        .await;
    Mock::given(path_regex(format!("^{REST}/(setting|halt|ehr)")))
        .respond_with(problem(403, &["synthetic-rule synthetic.path"]))
        .mount(&console.ferrotask)
        .await;
}

#[tokio::test]
async fn no_authoring_page_reads_an_instance_or_a_patient() {
    let console = Console::start().await;
    mount_artefact(&console, PLAN_ID, ArtefactKind::Tp, AUTHORED).await;
    mount_dry_run(
        &console,
        ResponseTemplate::new(200).set_body_string(r#"{"_type":"VALIDATION_REPORT"}"#),
    )
    .await;
    mount_load(
        &console,
        ResponseTemplate::new(201).set_body_string(format!(r#"{{"uid":"{PLAN_ID}"}}"#)),
    )
    .await;
    refuse_the_operator_routes(&console).await;
    let cookie = console.sign_in(AUTHOR, SECOND_TOKEN).await;
    let mut drawn = Vec::new();
    for page in [
        String::from("/authoring/work-plan"),
        String::from("/authoring/task-definition"),
        String::from("/authoring/decision-module"),
        format!("/definitions/{}/edit", encoded(PLAN_ID)),
    ] {
        let (response, body) = console.get(&page, &cookie).await;
        assert_eq!(StatusCode::OK, response.status(), "{page}");
        drawn.push((page, body));
    }
    let (response, body) = console
        .post(
            "/authoring/work-plan",
            &cookie,
            &plan_post(&[("intent", "check")]),
        )
        .await;
    assert_eq!(StatusCode::OK, response.status());
    drawn.push((String::from("the checked work plan"), body));
    let (response, _) = console
        .post(
            "/authoring/work-plan",
            &cookie,
            &plan_post(&[("intent", "save")]),
        )
        .await;
    assert_eq!(StatusCode::SEE_OTHER, response.status());
    for (page, body) in &drawn {
        for leak in ["ehr_id", "/ehr/", "/instances/", "patient/"] {
            assert!(!body.contains(leak), "{page} shows {leak}");
        }
    }
    let read: Vec<String> = console
        .ferrotask
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|request| request.url.path().to_owned())
        .collect();
    assert!(!read.is_empty(), "the pages call the server");
    for route in &read {
        assert!(
            route.starts_with(&format!("{REST}/definition")),
            "an authoring page calls only the definitions, never {route}"
        );
    }
}

#[tokio::test]
async fn an_author_without_the_operator_role_reaches_the_definitions_and_no_instance_page() {
    let console = Console::start().await;
    mount_definitions(&console, SECOND_TOKEN).await;
    refuse_the_operator_routes(&console).await;
    let cookie = console.sign_in("Author One", SECOND_TOKEN).await;
    for page in pages() {
        let (response, body) = console.get(&page, &cookie).await;
        assert_eq!(StatusCode::OK, response.status(), "{page} is reached");
        assert!(body.contains(MODULE), "{page} draws the artefact");
    }
    for page in [
        "/",
        "/instances/5b0e1c7a-0000-4000-8000-00000000a001",
        "/instances/5b0e1c7a-0000-4000-8000-00000000a001/history",
        "/deployments",
        "/queues",
        "/halts",
        "/settings",
    ] {
        let (response, body) = console.get(page, &cookie).await;
        assert_eq!(StatusCode::FORBIDDEN, response.status(), "{page}");
        assert!(body.contains("You may not see this page"), "{page}");
        assert!(
            body.contains("href=\"/definitions\""),
            "{page} offers the way to the definitions"
        );
        assert_no_error_body(&body);
    }
}

#[tokio::test]
async fn no_definitions_page_reads_an_instance_or_a_patient() {
    let console = Console::start().await;
    mount_definitions(&console, FIRST_TOKEN).await;
    refuse_the_operator_routes(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    for page in pages() {
        let (response, body) = console.get(&page, &cookie).await;
        assert_eq!(StatusCode::OK, response.status(), "{page}");
        for leak in ["ehr_id", "/ehr/", "/instances/5b0e", "subject"] {
            assert!(!body.contains(leak), "{page} shows {leak}");
        }
    }
    let read: Vec<String> = console
        .ferrotask
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|request| request.url.path().to_owned())
        .collect();
    assert!(!read.is_empty(), "the pages read the server");
    for route in &read {
        assert!(
            route.starts_with(&format!("{REST}/definition")),
            "a definitions page reads only the artefacts, never {route}"
        );
        assert!(
            !route.starts_with(OPERATOR),
            "no definitions page calls an operator route, whose instance views write an access record"
        );
    }
}

/// Asserts `page`, answered as `response` with `body`, takes every
/// stylesheet and script from FerroUI's served prefix and carries no style
/// or script of its own.
fn assert_drawn_from_ferroui(page: &str, response: &http::Response<()>, body: &str) {
    let policy = response
        .headers()
        .get("content-security-policy")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    for directive in ["script-src 'self'", "style-src 'self'"] {
        assert!(policy.contains(directive), "{page} answers {policy}");
    }
    assert!(!policy.contains("unsafe-inline"), "{page} answers {policy}");
    for own in [
        "<style",
        " style=\"",
        " onclick=",
        " onload=",
        " onsubmit=",
        " onchange=",
    ] {
        assert!(!body.contains(own), "{page} carries {own}");
    }
    let served = format!("=\"{PREFIX}/");
    for (start, _) in body.match_indices("<script") {
        let rest = body.get(start..).expect("the tag starts on a character");
        let tag = rest
            .get(..rest.find('>').expect("the tag ends"))
            .expect("the tag ends on a character");
        assert!(tag.contains(&format!("src{served}")), "{page}: {tag}");
        assert!(
            rest.get(tag.len()..)
                .is_some_and(|after| after.starts_with("></script>")),
            "{page}: a script with a body"
        );
    }
    let mut sheets = 0;
    for (start, _) in body.match_indices("<link") {
        let rest = body.get(start..).expect("the tag starts on a character");
        let tag = rest
            .get(..rest.find('>').expect("the tag ends"))
            .expect("the tag ends on a character");
        if tag.contains("rel=\"stylesheet\"") {
            assert!(tag.contains(&format!("href{served}")), "{page}: {tag}");
            sheets += 1;
        }
    }
    assert!(sheets > 0, "{page} links FerroUI's stylesheet");
}

#[tokio::test]
async fn every_definitions_page_is_drawn_from_ferroui_alone() {
    let console = Console::start().await;
    mount_definitions(&console, FIRST_TOKEN).await;
    mount_artefact(&console, PLAN_ID, ArtefactKind::Tp, AUTHORED).await;
    let cookie = console.sign_in(AUTHOR, FIRST_TOKEN).await;
    let mut drawn = pages().to_vec();
    drawn.extend([
        String::from("/authoring/work-plan"),
        String::from("/authoring/task-definition"),
        String::from("/authoring/decision-module"),
        format!("/definitions/{}/edit", encoded(PLAN_ID)),
    ]);
    for page in drawn {
        let (response, body) = console.get(&page, &cookie).await;
        assert_eq!(StatusCode::OK, response.status(), "{page}");
        assert_drawn_from_ferroui(&page, &response, &body);
    }
}

// NOTE: PROC 2.0.0 draft, "Definition identifiers": the `class` part of a `DEFINITION_ID` names a work plan or a task definition.
#[tokio::test]
async fn the_definitions_page_names_a_work_plan_and_a_task_definition_by_their_class() {
    let console = Console::start().await;
    let listed = |kind, declared_id: &str| Artefact {
        content_hash: format!("{:x}", declared_id.len()),
        kind,
        declared_id: declared_id.to_owned(),
        version_label: String::from("1.0.0"),
        authors: vec![String::from("Synthetic Author")],
        approval_state: ApprovalState::Draft,
        uploaded_at: String::from("2026-12-01T09:00:00Z"),
    };
    let plan = "org.example::openEHR-PROC-WORK_PLAN.synthetic_round.v1.0.0";
    let task = "org.example::openEHR-PROC-TASK_DEFINITION.synthetic_check.v1.0.0";
    Mock::given(method("GET"))
        .and(path(format!("{REST}/definition")))
        .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(json(&vec![
            listed(ArtefactKind::Tp, plan),
            listed(ArtefactKind::Tp, task),
            listed(ArtefactKind::Cds, MODULE),
        ])))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/definitions", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    let row = |id: &str| {
        body.split("<tr>")
            .find(|row| row.contains(id))
            .unwrap_or_else(|| panic!("no row of {id}: {body}"))
            .to_owned()
    };
    assert!(row(plan).contains("Work plan"), "{}", row(plan));
    assert!(row(task).contains("Task definition"), "{}", row(task));
    assert!(!row(task).contains("Work plan"), "{}", row(task));
    assert!(row(MODULE).contains("Decision module"), "{}", row(MODULE));
}
