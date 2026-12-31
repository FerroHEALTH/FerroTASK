// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every document that shows no instance, the operator API's governance
//! reads and the REST API's artefact answers, populated in full, names no
//! patient, subject key, clinical value or error body, reads back as it was
//! written, and refuses a member it does not define.

#![expect(
    clippy::disallowed_types,
    reason = "the documents are read and written as JSON, their wire form"
)]

use std::collections::BTreeMap;

use ferrotask_operator_api::artefact::{
    Approval, ApprovalRecord, ApprovalState, Artefact, Described, Grant, Handled, Handling,
    LoadReport, Move, MoveKind, NotStarted,
};
use ferrotask_operator_api::governance::{
    ActionPage, ArtefactRate, CommitQueue, DeliveryQueue, DeploymentPage, DeploymentSummary,
    DispatchQueue, JournalQueue, OperatorAction, QueueReport, RatePage, SchedulerState,
};
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// The members that would name a patient, reach one through a key, or
/// carry a clinical value or a CDR error body.
const PATIENT: [&str; 17] = [
    "subject",
    "ehr_id",
    "encounter",
    "based_on",
    "focus",
    "owner",
    "performer",
    "entries",
    "reported_entries",
    "decision_result",
    "context",
    "key_id",
    "body",
    "composition",
    "cdr_subject",
    "parameters",
    "decision_record",
];

fn deployments() -> DeploymentPage {
    DeploymentPage {
        deployments: vec![DeploymentSummary {
            uid: "4c1d2e3f-0000-4a5b-8c9d-0e1f2a3b4c5d".to_owned(),
            version: 2,
            definition: "org.example::openEHR-CDS-DECISION_MODULE.demo.v1.0.0".to_owned(),
            kind: ArtefactKind::Cds,
            content_hash: "ab".repeat(32),
            automation_ceiling: Some("proposal".to_owned()),
            data_category: "local|demo".to_owned(),
            deployed_by: "deployer-1".to_owned(),
            deployed_time: "2026-03-01T08:00:00.000000Z".to_owned(),
        }],
    }
}

fn queues() -> QueueReport {
    QueueReport {
        measured_at: "2026-03-01T08:00:00.000000Z".to_owned(),
        commit_points: CommitQueue {
            intent: 1,
            commit_pending: 2,
            held: 3,
            next_attempt: Some("2026-03-01T08:01:00.000000Z".to_owned()),
        },
        dispatch: DispatchQueue {
            due: 4,
            held: 5,
            open: 6,
            cancellations_owed: 7,
        },
        deliveries: DeliveryQueue { failing: 8 },
        journal: JournalQueue { unpublished: 9 },
        scheduler: SchedulerState {
            armed: 10,
            overdue: 11,
            oldest_overdue: Some("2026-03-01T07:59:00.000000Z".to_owned()),
            firing: 12,
        },
    }
}

fn rates() -> RatePage {
    RatePage {
        artefacts: vec![ArtefactRate {
            definition: "org.example::openEHR-CDS-DECISION_MODULE.demo.v1.0.0".to_owned(),
            content_hash: "ab".repeat(32),
            cards: 10,
            accepted: 9,
            overridden: 1,
        }],
    }
}

fn actions() -> ActionPage {
    ActionPage {
        actions: vec![OperatorAction {
            sequence: 7,
            entry_type: "setting".to_owned(),
            signing_role: "application".to_owned(),
            made_at: "2026-03-01T07:00:00.000000Z".to_owned(),
            actor: Some("approver-1".to_owned()),
            step: Some("approved".to_owned()),
            artefact: Some("ab".repeat(32)),
            deployment: Some("4c1d2e3f-0000-4a5b-8c9d-0e1f2a3b4c5d".to_owned()),
            group: Some("automation".to_owned()),
            scope: Some("global".to_owned()),
        }],
    }
}

fn artefact() -> Artefact {
    Artefact {
        content_hash: "ab".repeat(32),
        kind: ArtefactKind::Tp,
        declared_id: "org.example.ward::openEHR-PROC-WORK_PLAN.round.v1.0.0".to_owned(),
        version_label: "1.0.0".to_owned(),
        authors: vec!["author-1".to_owned()],
        approval_state: ApprovalState::Approved,
        lifecycle_state: Some(LifecycleState::Published),
        uploaded_at: "2026-03-01T07:00:00Z".to_owned(),
    }
}

fn grant(withdraws: Option<&str>) -> Grant {
    Grant {
        uid: "grant-2".to_owned(),
        artefact: "ab".repeat(32),
        state: "withdrawn".to_owned(),
        withdraws: withdraws.map(str::to_owned),
        outputs: vec!["risk_score".to_owned()],
        tasks: vec!["t1".to_owned()],
        approver: "approver-1".to_owned(),
        at: "2026-03-01T07:30:00Z".to_owned(),
        reason: "reviewed".to_owned(),
        risk_reference: "risk-1".to_owned(),
        art22: "law".to_owned(),
        art9: "substantial_public_interest".to_owned(),
        measures_reference: "measures-1".to_owned(),
        assessment_reference: "dpia-1".to_owned(),
        templates: vec!["cd".repeat(32)],
    }
}

fn records() -> Vec<ApprovalRecord> {
    vec![
        ApprovalRecord::Approval(Approval {
            uid: "1".to_owned(),
            artefact: "ab".repeat(32),
            state: "approved".to_owned(),
            approver: "approver-1".to_owned(),
            role: "clinical-approver".to_owned(),
            at: "2026-03-01T07:10:00Z".to_owned(),
            reason: "reviewed".to_owned(),
            risk_reference: "risk-1".to_owned(),
            action_classes: BTreeMap::from([("risk_score".to_owned(), "score".to_owned())]),
            templates: vec!["cd".repeat(32)],
        }),
        ApprovalRecord::Grant(grant(None)),
        ApprovalRecord::Withdrawal(grant(Some("grant-1"))),
    ]
}

fn report() -> LoadReport {
    LoadReport {
        outputs: vec![Handled {
            path: "/outputs/0".to_owned(),
            output: Some("risk_score".to_owned()),
            class: Some("score".to_owned()),
            operation: Some("lab/order".to_owned()),
            handling: Handling::Grantable,
        }],
        dispatches: Vec::new(),
        a2b: vec!["score".to_owned()],
        refusals: vec!["/outputs/1: refused".to_owned()],
        moves: vec![
            Move {
                path: "/plans/0/body/members/0/start".to_owned(),
                kind: MoveKind::Start,
                confirmation: Some("required".to_owned()),
                person_confirms: true,
                authorisation_lifts: false,
            },
            Move {
                path: "/plans/0/body/members/1/priority".to_owned(),
                kind: MoveKind::Priority,
                confirmation: None,
                person_confirms: true,
                authorisation_lifts: true,
            },
        ],
    }
}

/// Every populated document, as JSON.
fn documents() -> Vec<Value> {
    vec![
        serde_json::to_value(deployments()).unwrap(),
        serde_json::to_value(queues()).unwrap(),
        serde_json::to_value(rates()).unwrap(),
        serde_json::to_value(actions()).unwrap(),
        serde_json::to_value(artefact()).unwrap(),
        serde_json::to_value(records()).unwrap(),
        serde_json::to_value(report()).unwrap(),
    ]
}

/// Every member name of `document` at any depth.
fn names(document: &Value, into: &mut Vec<String>) {
    match document {
        Value::Object(members) => {
            for (name, value) in members {
                into.push(name.clone());
                names(value, into);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| names(item, into)),
        _ => {}
    }
}

#[test]
fn no_document_names_a_patient_a_key_or_a_clinical_value() {
    for document in documents() {
        let mut found = Vec::new();
        names(&document, &mut found);
        for name in &found {
            assert!(!PATIENT.contains(&name.as_str()), "{name} is left out");
        }
    }
}

/// Holds `document` equal to itself read back from its JSON.
fn reads_back<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(document: &T) {
    let written = serde_json::to_value(document).unwrap();
    assert_eq!(
        *document,
        serde_json::from_value::<T>(written).unwrap(),
        "the document reads back"
    );
}

#[test]
fn every_document_reads_back_as_it_was_written() {
    reads_back(&deployments());
    reads_back(&queues());
    reads_back(&rates());
    reads_back(&actions());
    reads_back(&artefact());
    reads_back(&records());
    reads_back(&report());
}

#[test]
fn an_artefact_names_its_lifecycle_state_only_when_it_has_one() {
    let written = serde_json::to_value(artefact()).unwrap();
    assert_eq!("published", written["lifecycle_state"]);
    let undeclared = Artefact {
        lifecycle_state: None,
        ..artefact()
    };
    let written = serde_json::to_value(&undeclared).unwrap();
    assert!(written.get("lifecycle_state").is_none(), "{written}");
    reads_back(&undeclared);
}

/// Holds `document` with a `left_out` member added at `pointer` refused.
fn refuses<T: Serialize + DeserializeOwned>(document: &T, pointer: &str) {
    for left_out in PATIENT {
        let mut written = serde_json::to_value(document).unwrap();
        written
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(left_out.to_owned(), Value::from("7d1c2b3a-0000-4e5f-8a9b"));
        assert!(
            serde_json::from_value::<T>(written).is_err(),
            "{left_out} is refused at {pointer}"
        );
    }
}

#[test]
fn a_document_naming_a_left_out_member_is_refused() {
    refuses(&deployments(), "/deployments/0");
    refuses(&queues(), "");
    refuses(&queues(), "/scheduler");
    refuses(&rates(), "/artefacts/0");
    refuses(&actions(), "/actions/0");
    refuses(&artefact(), "");
    refuses(&records(), "/0");
    refuses(&records(), "/1");
    refuses(&report(), "");
    refuses(&report(), "/outputs/0");
}

#[test]
fn an_approval_record_names_its_class_in_its_type() {
    let written = serde_json::to_value(records()).unwrap();
    assert_eq!("APPROVAL", written[0]["_type"]);
    assert_eq!("AUTOMATION_GRANT", written[1]["_type"]);
    assert_eq!("GRANT_WITHDRAWAL", written[2]["_type"]);
    assert_eq!(Value::Null, written[1]["withdraws"]);
    assert_eq!("grant-1", written[2]["withdraws"]);
}

#[test]
fn an_operator_action_names_when_its_change_was_made_and_is_refused_without_it() {
    let mut written = serde_json::to_value(actions()).unwrap();
    assert_eq!(
        "2026-03-01T07:00:00.000000Z",
        written["actions"][0]["made_at"]
    );
    written["actions"][0]
        .as_object_mut()
        .unwrap()
        .remove("made_at");
    assert!(serde_json::from_value::<ActionPage>(written).is_err());
}

/// The synthetic artefact with a definition of one member.
fn described() -> Described {
    Described {
        artefact: artefact(),
        not_started: vec![NotStarted {
            path: "/plans/0/body/members/0".to_owned(),
            class: "DECISION_TASK".to_owned(),
        }],
        definition: serde_json::value::to_raw_value(&serde_json::json!({"_type": "WORK_PLAN"}))
            .unwrap(),
    }
}

#[test]
fn a_described_artefact_reads_back_with_its_definition() {
    let written = serde_json::to_string(&described()).unwrap();
    let read: Described = serde_json::from_str(&written).unwrap();
    assert_eq!(artefact(), read.artefact);
    assert_eq!(described().not_started, read.not_started);
    assert_eq!(r#"{"_type":"WORK_PLAN"}"#, read.definition.get());
}

#[test]
fn a_described_artefact_naming_a_left_out_member_is_refused() {
    refuses(&described(), "");
}

#[test]
fn a_described_artefact_without_its_definition_is_refused() {
    let mut written = serde_json::to_value(described()).unwrap();
    written.as_object_mut().unwrap().remove("definition");
    assert!(serde_json::from_value::<Described>(written).is_err());
}

#[test]
fn a_described_artefact_that_says_not_what_is_left_unstarted_is_refused() {
    let mut written = serde_json::to_value(described()).unwrap();
    written.as_object_mut().unwrap().remove("not_started");
    assert!(serde_json::from_value::<Described>(written).is_err());
}
