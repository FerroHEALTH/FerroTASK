// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The approval of classes and the enabling of an A2b grant
//! (`docs/architecture.md` sections 10.2 and 10.3, section 10.4 item 5).

use std::collections::BTreeMap;

use ferrotask_engine::automation::approval::{
    ApprovalRefused, Approved, Author, BasisRequest, ClassProblem, Confirmation, Grant,
    GrantProblem, GrantRequest, approve,
};
use ferrotask_engine::automation::class::{A2bAction, RmClass};
use ferrotask_engine::automation::load::{
    ArtefactDecl, Dispatch, DispatchDecl, Handling, OutputDecl, Refusal,
};
use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_operator_api::artefact_change::{Art9Ground, Art22Ground};
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;

use crate::automation::{FixedSystems, SYSTEM, grant_request, key, unattended};

fn score_artefact() -> ArtefactDecl {
    ArtefactDecl {
        outputs: vec![unattended(ActionClass::Score, RmClass::Observation)],
        ..ArtefactDecl::default()
    }
}

fn confirm(class: ActionClass) -> Confirmation {
    Confirmation {
        outputs: BTreeMap::from([("risk_score".to_owned(), class)]),
        operations: BTreeMap::new(),
    }
}

fn approved() -> Approved {
    approve(
        &score_artefact(),
        &confirm(ActionClass::Score),
        &FixedSystems::default(),
    )
    .expect("the approval holds")
}

#[test]
fn the_approval_records_the_confirmed_classes_and_the_a2b_actions() {
    let approved = approved();
    assert_eq!(approved.classes["risk_score"], ActionClass::Score);
    assert_eq!(
        approved.report.a2b().into_iter().collect::<Vec<_>>(),
        [A2bAction::Score]
    );
}

// NOTE: CDS 3.0.0 draft master03: the module carries each class, so a changed class is a new module version.
#[test]
fn a_confirmation_that_differs_from_the_class_the_module_carries_is_refused() {
    let refused = approve(
        &score_artefact(),
        &confirm(ActionClass::ObservationNote),
        &FixedSystems::default(),
    );
    assert_eq!(
        refused,
        Err(ApprovalRefused::Classes(vec![
            ClassProblem::OutputClassDiffers {
                output: "risk_score".to_owned(),
                carried: "score".to_owned(),
                confirmed: "observation_note".to_owned(),
            }
        ]))
    );
}

#[test]
fn a_confirmed_class_the_load_refuses_refuses_the_approval() {
    let artefact = ArtefactDecl {
        outputs: vec![unattended(
            ActionClass::DischargeTransfer,
            RmClass::AdminEntry,
        )],
        ..ArtefactDecl::default()
    };
    let refused = approve(
        &artefact,
        &confirm(ActionClass::DischargeTransfer),
        &FixedSystems::default(),
    );
    let Err(ApprovalRefused::Load(refused)) = refused else {
        panic!("expected a load refusal, got {refused:?}");
    };
    assert_eq!(
        refused.refusals[0].refusal,
        Refusal::DeniedUnattended("discharge_transfer".to_owned())
    );
}

#[test]
fn an_observation_note_reaches_a_person() {
    let artefact = ArtefactDecl {
        outputs: vec![OutputDecl {
            trigger: Trigger::PatientData,
            ..unattended(ActionClass::ObservationNote, RmClass::Observation)
        }],
        ..ArtefactDecl::default()
    };
    let approved = approve(
        &artefact,
        &confirm(ActionClass::ObservationNote),
        &FixedSystems::default(),
    )
    .unwrap();
    assert_eq!(approved.report.outputs[0].handling, Handling::Proposal);
    assert!(approved.report.a2b().is_empty());
}

#[test]
fn every_output_needs_a_confirmed_class_and_no_other_is_named() {
    let confirmation = Confirmation {
        outputs: BTreeMap::from([("other_score".to_owned(), ActionClass::Score)]),
        operations: BTreeMap::new(),
    };
    let refused = approve(&score_artefact(), &confirmation, &FixedSystems::default());
    assert_eq!(
        refused,
        Err(ApprovalRefused::Classes(vec![
            ClassProblem::Unconfirmed("risk_score".to_owned()),
            ClassProblem::UnknownOutput("other_score".to_owned()),
        ]))
    );
}

fn calling(operation: &str) -> ArtefactDecl {
    ArtefactDecl {
        dispatches: vec![DispatchDecl {
            path: "/definition/tasks/1".to_owned(),
            dispatch: Dispatch::SystemRequest {
                service: SYSTEM.to_owned(),
                operation: operation.to_owned(),
                firing: Firing::NonHuman,
            },
            trigger: Trigger::Workflow,
        }],
        ..ArtefactDecl::default()
    }
}

fn operation(class: ActionClass) -> Confirmation {
    Confirmation {
        outputs: BTreeMap::new(),
        operations: BTreeMap::from([((SYSTEM.to_owned(), "notify".to_owned()), class)]),
    }
}

#[test]
fn the_approval_records_every_called_operation_with_its_class() {
    let systems = FixedSystems::default().with("notify", ActionClass::Logistics);
    let approved = approve(
        &calling("notify"),
        &operation(ActionClass::Logistics),
        &systems,
    )
    .unwrap();
    let recorded = &approved.operations[&(SYSTEM.to_owned(), "notify".to_owned())];
    assert_eq!(recorded.class, ActionClass::Logistics);
    assert_eq!(recorded.signature, "notify(order_id: String)");
}

#[test]
fn an_operation_whose_class_is_not_confirmed_is_refused() {
    let systems = FixedSystems::default().with("notify", ActionClass::Logistics);
    assert_eq!(
        approve(&calling("notify"), &Confirmation::default(), &systems),
        Err(ApprovalRefused::Classes(vec![
            ClassProblem::OperationUnconfirmed {
                service: SYSTEM.to_owned(),
                operation: "notify".to_owned(),
            }
        ]))
    );
    assert_eq!(
        approve(&calling("notify"), &operation(ActionClass::Score), &systems),
        Err(ApprovalRefused::Classes(vec![
            ClassProblem::OperationClassDiffers {
                service: SYSTEM.to_owned(),
                operation: "notify".to_owned(),
                declared: "logistics".to_owned(),
                confirmed: "score".to_owned(),
            }
        ]))
    );
}

fn request() -> GrantRequest {
    grant_request(key("artefact-1", "opt-1"), &[A2bAction::Score])
}

fn problems(request: GrantRequest) -> Vec<GrantProblem> {
    match Grant::enable(request, &approved()) {
        Err(refused) => refused.problems,
        Ok(grant) => panic!("expected a refusal, got {grant:?}"),
    }
}

#[test]
fn a_grant_with_every_check_passed_is_enabled() {
    let grant = Grant::enable(request(), &approved()).expect("the grant is enabled");
    assert!(grant.covers(&key("artefact-1", "opt-1"), A2bAction::Score));
    assert_eq!(grant.basis().art22, Art22Ground::Law);
    assert_eq!(serde_json::to_value(grant.basis()).unwrap()["art22"], "law");
    assert_eq!(grant.basis().assessment_reference, "DPIA-TEST-1");
}

#[test]
fn a_changed_artefact_hash_lapses_the_grant() {
    let grant = Grant::enable(request(), &approved()).unwrap();
    assert!(!grant.covers(&key("artefact-2", "opt-1"), A2bAction::Score));
}

#[test]
fn a_changed_opt_hash_lapses_the_grant() {
    let grant = Grant::enable(request(), &approved()).unwrap();
    assert!(!grant.covers(&key("artefact-1", "opt-2"), A2bAction::Score));
}

/// A `priority` grant on a plan whose items `patient` have a
/// patient-derived priority, naming `tasks`.
fn priority_request(tasks: &[&str], patient: &[&str]) -> GrantRequest {
    let mut request = grant_request(key("plan-1", "opt-1"), &[A2bAction::Priority]);
    request.tasks = tasks.iter().map(|task| (*task).to_owned()).collect();
    request.patient_priorities = patient.iter().map(|task| (*task).to_owned()).collect();
    request
}

#[test]
fn a_priority_grant_names_tasks_whose_priority_is_patient_derived() {
    let grant = Grant::enable(priority_request(&["triage"], &["triage"]), &approved())
        .expect("the grant is enabled");
    assert!(grant.covers(&key("plan-1", "opt-1"), A2bAction::Priority));
    assert_eq!(
        vec!["triage"],
        grant.tasks().iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert_eq!(
        problems(priority_request(&["triage", "review"], &["triage"])),
        vec![GrantProblem::NotPatientPriority("review".to_owned())]
    );
    assert_eq!(
        problems(priority_request(&[], &["triage"])),
        vec![GrantProblem::TasksAndPriority]
    );
    let mut score = request();
    score.tasks = std::iter::once("triage".to_owned()).collect();
    score.patient_priorities = score.tasks.clone();
    assert_eq!(
        problems(score),
        vec![GrantProblem::TasksAndPriority],
        "a score grant names no tasks"
    );
}

#[test]
fn a_priority_grant_on_a_plan_with_no_patient_derived_priority_is_refused() {
    assert_eq!(
        problems(priority_request(&["triage"], &[])),
        vec![
            GrantProblem::NotProduced(A2bAction::Priority),
            GrantProblem::NotPatientPriority("triage".to_owned())
        ]
    );
}

/// A change that blanks one basis field.
type Blank = fn(&mut BasisRequest);

#[test]
fn each_missing_basis_field_refuses_the_grant() {
    let cases: [(Blank, GrantProblem); 4] = [
        (|b| b.art22 = None, GrantProblem::NoArt22Ground),
        (|b| b.art9 = None, GrantProblem::NoArt9Ground),
        (
            |b| b.measures_reference = None,
            GrantProblem::NoMeasuresReference,
        ),
        (
            |b| b.assessment_reference = Some("  ".to_owned()),
            GrantProblem::NoAssessmentReference,
        ),
    ];
    for (blank, expected) in cases {
        let mut request = request();
        blank(&mut request.basis);
        assert_eq!(
            problems(request),
            std::slice::from_ref(&expected),
            "{expected:?}"
        );
    }
}

#[test]
fn every_art22_ground_stands_with_either_art9_ground() {
    for art22 in [
        Art22Ground::Contract,
        Art22Ground::Law,
        Art22Ground::ExplicitConsent,
    ] {
        for art9 in [
            Art9Ground::ExplicitConsent,
            Art9Ground::SubstantialPublicInterest,
        ] {
            let mut request = request();
            request.basis.art22 = Some(art22);
            request.basis.art9 = Some(art9);
            assert!(
                Grant::enable(request, &approved()).is_ok(),
                "{art22:?} with {art9:?}"
            );
        }
    }
}

// NOTE: FerroHEALTH governance profile, ART22_GROUND and ART9_GROUND: a token outside either list does not read.
#[test]
fn a_ground_outside_the_profile_enumeration_does_not_read() {
    assert!(serde_json::from_str::<Art22Ground>("\"b\"").is_err());
    assert!(serde_json::from_str::<Art9Ground>("\"g\"").is_err());
    assert_eq!(
        Art22Ground::ExplicitConsent,
        serde_json::from_str("\"explicit_consent\"").unwrap()
    );
}

#[test]
fn an_approver_who_is_a_named_author_is_refused() {
    let mut by_identity = request();
    by_identity.approver = "author-test-1".to_owned();
    assert_eq!(problems(by_identity), [GrantProblem::ApproverIsAuthor]);
    let mut by_name = request();
    by_name.approver = "Author Test".to_owned();
    assert_eq!(problems(by_name), [GrantProblem::ApproverIsAuthor]);
}

#[test]
fn an_approver_who_uploaded_the_artefact_is_refused() {
    let mut request = request();
    request.approver = "uploader-test-1".to_owned();
    assert_eq!(problems(request), [GrantProblem::ApproverIsUploader]);
}

#[test]
fn an_artefact_naming_no_author_cannot_be_granted() {
    let mut request = request();
    request.authors.clear();
    assert_eq!(problems(request), [GrantProblem::NoAuthor]);
}

#[test]
fn an_author_the_author_table_does_not_map_refuses_the_grant() {
    let mut request = request();
    request.authors.push(Author {
        name: "Other Author".to_owned(),
        identity: None,
    });
    assert_eq!(problems(request), [GrantProblem::UnmappedAuthor(1)]);
}

#[test]
fn only_a_clinical_approver_enables_a_grant() {
    let mut request = request();
    request.clinical_approver = false;
    assert_eq!(problems(request), [GrantProblem::NotClinicalApprover]);
}

#[test]
fn a_grant_covers_only_actions_the_artefact_produces() {
    let note = approve(
        &ArtefactDecl {
            outputs: vec![unattended(
                ActionClass::ObservationNote,
                RmClass::Observation,
            )],
            ..ArtefactDecl::default()
        },
        &confirm(ActionClass::ObservationNote),
        &FixedSystems::default(),
    )
    .expect("the approval holds");
    assert_eq!(
        Grant::enable(request(), &note)
            .map(|_| ())
            .unwrap_err()
            .problems,
        [GrantProblem::NotProduced(A2bAction::Score)]
    );
    let mut empty = request();
    empty.actions.clear();
    assert_eq!(problems(empty), [GrantProblem::NoAction]);
}

#[test]
fn a_grant_records_its_reason_and_risk_reference() {
    let mut request = request();
    request.reason = String::new();
    request.risk_reference = String::new();
    assert_eq!(
        problems(request),
        [GrantProblem::NoReason, GrantProblem::NoRiskReference]
    );
}

#[test]
fn a_grant_debug_names_no_person() {
    let grant = Grant::enable(request(), &approved()).unwrap();
    let rendered = format!("{grant:?} {:?}", request());
    for person in [
        "approver-test-1",
        "author-test-1",
        "Author Test",
        "uploader-test-1",
    ] {
        assert!(!rendered.contains(person), "{person} in {rendered}");
    }
}
