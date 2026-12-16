// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The artefact, deployment, queue, rate and audit pages, each read with
//! the operator's own token.

use std::collections::BTreeMap;

use ferrotask_operator_api::artefact::{
    Approval, ApprovalRecord, ApprovalState, Artefact, Grant, Handled, Handling, LoadReport,
};
use ferrotask_operator_api::governance::{
    ActionPage, ArtefactRate, CommitPointPage, CommitQueue, DeliveryQueue, DeploymentPage,
    DeploymentSummary, DispatchQueue, JournalQueue, OperatorAction, QueueReport, RatePage,
    SchedulerState, WaitingCommit, WaitingState,
};
use ferrotask_operator_api::paths::{OPERATOR, REST};
use ferrotask_operator_api::settings::schema::{ArtefactKind, Automation};
use http::StatusCode;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Console, FIRST_TOKEN, assert_no_error_body, bearer, problem};

/// The declared id of the synthetic decision module.
pub(crate) const MODULE: &str = "synthetic.decision_module.v1";

/// The free-text reason of the synthetic approval, which no page shows.
pub(crate) const REASON: &str = "synthetic approval reason text";

/// The body `document` serializes to.
fn json(document: &impl serde::Serialize) -> String {
    serde_json::to_string(document).expect("the fixture serializes")
}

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
    };
    (artefact, records, report)
}

/// The synthetic deployments, queues, rates and operator actions.
fn operator_fixtures() -> (DeploymentPage, QueueReport, RatePage, ActionPage) {
    let deployments = DeploymentPage {
        deployments: vec![DeploymentSummary {
            uid: String::from("synthetic-deployment"),
            version: 2,
            definition: String::from(MODULE),
            kind: ArtefactKind::Cds,
            content_hash: String::from("ab12"),
            automation_ceiling: Some(String::from("proposal")),
            data_category: String::from("local|synthetic"),
            deployed_by: String::from("synthetic-deployer"),
            deployed_time: String::from("2026-12-02T09:00:00Z"),
        }],
    };
    let queues = QueueReport {
        measured_at: String::from("2026-12-03T09:00:00Z"),
        commit_points: CommitQueue {
            intent: 3,
            commit_pending: 1,
            held: 2,
            next_attempt: Some(String::from("2026-12-03T09:05:00Z")),
        },
        dispatch: DispatchQueue {
            due: 4,
            held: 0,
            open: 5,
            cancellations_owed: 0,
        },
        deliveries: DeliveryQueue { failing: 0 },
        journal: JournalQueue { unpublished: 6 },
        scheduler: SchedulerState {
            armed: 7,
            overdue: 8,
            oldest_overdue: Some(String::from("2026-12-03T08:00:00Z")),
            firing: 0,
        },
    };
    let rates = RatePage {
        artefacts: vec![ArtefactRate {
            definition: String::from(MODULE),
            content_hash: String::from("ab12"),
            cards: 40,
            accepted: 39,
            overridden: 1,
        }],
    };
    let actions = ActionPage {
        actions: vec![OperatorAction {
            sequence: 11,
            entry_type: String::from("halt"),
            signing_role: String::from("application"),
            made_at: String::from("2026-03-01T07:00:00.000000Z"),
            actor: Some(String::from("synthetic-operator-subject")),
            step: None,
            artefact: None,
            deployment: None,
            group: None,
            scope: Some(String::from("global")),
        }],
    };
    (deployments, queues, rates, actions)
}

/// The synthetic waiting commit points, one in each waiting state.
fn waiting_fixture() -> CommitPointPage {
    CommitPointPage {
        commit_points: vec![
            WaitingCommit {
                commit_id: String::from("0c0a0000-0000-4000-8000-00000000c002"),
                state: WaitingState::CommitPending,
                artefact: String::from("ab12"),
                template_id: String::from("synthetic.template.v1"),
                attempts: 5,
                cdr_status: Some(503),
                refusal_class: Some(String::from("unavailable")),
                request_id: Some(String::from("synthetic-request-pending")),
                next_attempt: Some(String::from("2026-12-03T09:10:00.000000Z")),
            },
            WaitingCommit {
                commit_id: String::from("0c0a0000-0000-4000-8000-00000000c003"),
                state: WaitingState::Held,
                artefact: String::from("ab12"),
                template_id: String::from("synthetic.template.v1"),
                attempts: 1,
                cdr_status: Some(401),
                refusal_class: Some(String::from("unauthorised")),
                request_id: Some(String::from("synthetic-request-held")),
                next_attempt: None,
            },
        ],
    }
}

/// Mounts every read of the governance pages.
pub(crate) async fn mount_governance(console: &Console) {
    let (artefact, records, report) = artefact_fixtures();
    let (deployments, queues, rates, actions) = operator_fixtures();
    let automation = json(&Automation {
        unattended_clinical: false,
    });
    let bodies = [
        (format!("{REST}/definition"), json(&vec![artefact])),
        (
            format!("{REST}/definition/{MODULE}/approval"),
            json(&records),
        ),
        (format!("{REST}/definition/{MODULE}"), json(&report)),
        (format!("{OPERATOR}/deployment"), json(&deployments)),
        (format!("{OPERATOR}/queue"), json(&queues)),
        (format!("{OPERATOR}/commit_point"), json(&waiting_fixture())),
        (format!("{OPERATOR}/acceptance_rate"), json(&rates)),
        (format!("{OPERATOR}/operator_action"), json(&actions)),
        (
            format!("{REST}/setting"),
            format!(
                r#"[{{"group":"automation","version":1,"schema_version":1,"value":{automation}}}]"#
            ),
        ),
    ];
    for (route, body) in bodies {
        Mock::given(method("GET"))
            .and(path(route))
            .and(header("authorization", bearer(FIRST_TOKEN).as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&console.ferrotask)
            .await;
    }
}

/// The pages of this module.
pub(crate) fn pages() -> [String; 6] {
    [
        String::from("/artefacts"),
        format!("/artefacts/{MODULE}"),
        String::from("/deployments"),
        String::from("/queues"),
        String::from("/rates"),
        String::from("/audit"),
    ]
}

#[tokio::test]
async fn the_artefacts_page_lists_each_artefact_with_its_state() {
    let console = Console::start().await;
    mount_governance(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/artefacts", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains(MODULE));
    assert!(body.contains("Approved"));
    assert!(body.contains(&format!("/artefacts/{MODULE}")));
}

#[tokio::test]
async fn an_artefact_draws_its_approvals_grants_and_load_report() {
    let console = Console::start().await;
    mount_governance(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get(&format!("/artefacts/{MODULE}"), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("synthetic-approver"), "the approver is drawn");
    assert!(body.contains("Automation grant"), "the grant is drawn");
    assert!(body.contains("Grantable"), "the handling is drawn");
    assert!(
        !body.contains(REASON),
        "a reason a person wrote is not drawn"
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
            r#"{"outputs":[],"dispatches":[],"a2b":[],"refusals":["/outputs/0 synthetic refusal"]}"#,
        ))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get(&format!("/artefacts/{MODULE}"), &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("/outputs/0 synthetic refusal"));
}

#[tokio::test]
async fn the_deployments_page_draws_the_ceiling_and_the_switch() {
    let console = Console::start().await;
    mount_governance(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/deployments", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("synthetic-deployment"));
    assert!(body.contains("proposal"), "the ceiling is drawn");
    assert!(
        body.contains("Unattended clinical actions under a grant"),
        "the deployment switch is drawn"
    );
    assert!(body.contains("/settings/automation"));
}

#[tokio::test]
async fn a_policy_the_token_may_not_read_leaves_the_deployments_drawn() {
    let console = Console::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/deployment")))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"deployments":[]}"#))
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{REST}/setting")))
        .respond_with(problem(403, &[]))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/deployments", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("does not carry the scope that reads the automation setting"));
    assert_no_error_body(&body);
}

#[tokio::test]
async fn the_queues_page_draws_each_depth_and_the_scheduler() {
    let console = Console::start().await;
    mount_governance(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/queues", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("Commit pending"));
    assert!(body.contains("Timers overdue"));
    assert!(
        body.contains("2026-12-03T08:00:00Z"),
        "the oldest overdue timer is drawn"
    );
    assert!(
        body.contains("href=\"/halts\""),
        "the held points link the halts page"
    );
}

#[tokio::test]
async fn the_rates_page_draws_each_rate_as_a_whole_percent() {
    let console = Console::start().await;
    mount_governance(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/rates", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("39 (97 %)"), "the acceptance rate is drawn");
    assert!(body.contains("1 (2 %)"), "the override rate is drawn");
}

#[tokio::test]
async fn the_audit_page_draws_each_action_its_time_and_what_it_touched() {
    let console = Console::start().await;
    mount_governance(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/audit", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("synthetic-operator-subject"));
    assert!(body.contains("halt global"));
    assert!(
        body.contains("2026-03-01T07:00:00.000000Z"),
        "the time of the action's change is drawn"
    );
}

#[tokio::test]
async fn the_audit_pager_posts_its_offset() {
    let console = Console::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/operator_action")))
        .and(query_param("offset", "20"))
        .and(query_param("fetch", "20"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"actions":[]}"#))
        .expect(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, _) = console
        .post("/audit", &cookie, &[("page", "2"), ("size", "20")])
        .await;
    assert_eq!(StatusCode::OK, response.status());
}

#[tokio::test]
async fn the_queues_page_lists_each_waiting_commit_point_with_its_last_attempt() {
    let console = Console::start().await;
    mount_governance(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/queues", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("Waiting commit points"));
    for drawn in [
        "0c0a0000-0000-4000-8000-00000000c002",
        "503",
        "unavailable",
        "synthetic-request-pending",
        "2026-12-03T09:10:00.000000Z",
        "0c0a0000-0000-4000-8000-00000000c003",
        "401",
        "unauthorised",
        "synthetic-request-held",
        "Held by a halt",
    ] {
        assert!(body.contains(drawn), "{drawn} is drawn");
    }
}

#[tokio::test]
async fn the_queues_page_asks_for_the_page_the_pager_posts() {
    let console = Console::start().await;
    mount_governance(&console).await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/commit_point")))
        .and(query_param("offset", "10"))
        .and(query_param("fetch", "10"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"commit_points":[]}"#))
        .with_priority(1)
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console
        .post("/queues", &cookie, &[("page", "2"), ("size", "10")])
        .await;
    assert_eq!(StatusCode::OK, response.status());
    assert!(body.contains("No commit point waits on this page."));
}

#[tokio::test]
async fn a_refused_commit_point_listing_draws_no_error_body() {
    let console = Console::start().await;
    let (_, queues, _, _) = operator_fixtures();
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/queue")))
        .respond_with(ResponseTemplate::new(200).set_body_string(json(&queues)))
        .mount(&console.ferrotask)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/commit_point")))
        .respond_with(problem(503, &[]))
        .mount(&console.ferrotask)
        .await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (_response, body) = console.get("/queues", &cookie).await;
    assert_no_error_body(&body);
    assert!(!body.contains("Waiting commit points"));
}
