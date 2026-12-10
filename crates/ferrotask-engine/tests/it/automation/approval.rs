// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The approval of classes and the enabling of an A2b grant
//! (`docs/architecture.md` sections 10.2 and 10.3, section 10.4 item 5).

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::automation::approval::{
    ApprovalRefused, Approved, Art9Ground, Art22Ground, Author, BasisRequest, ClassProblem,
    Confirmation, Grant, GrantProblem, GrantRequest, approve,
};
use ferrotask_engine::automation::class::{A2bAction, ActionClass, RmClass};
use ferrotask_engine::automation::load::{
    ArtefactDecl, Dispatch, DispatchDecl, Handling, OutputDecl, Refusal,
};
use ferrotask_engine::automation::trigger::Trigger;
use ferrotask_engine::gdl2::program::{ContentHash, ProgramKey};

use crate::automation::{FixedPlans, FixedSystems, SYSTEM, unattended};

fn score_artefact() -> ArtefactDecl {
    ArtefactDecl {
        outputs: vec![unattended(ActionClass::Score, RmClass::Observation)],
        ..ArtefactDecl::default()
    }
}

fn confirm(class: ActionClass) -> Confirmation {
    Confirmation {
        outputs: BTreeMap::from([("gt0002".to_owned(), class)]),
        operations: BTreeMap::new(),
    }
}

fn approved() -> Approved {
    approve(
        &score_artefact(),
        &confirm(ActionClass::Score),
        &FixedSystems::default(),
        &FixedPlans::one(),
    )
    .expect("the approval holds")
}

#[test]
fn the_approval_records_the_confirmed_classes_and_the_a2b_actions() {
    let approved = approved();
    assert_eq!(approved.classes["gt0002"], ActionClass::Score);
    assert_eq!(
        approved.report.a2b().into_iter().collect::<Vec<_>>(),
        [A2bAction::Score]
    );
}

#[test]
fn a_corrected_class_is_checked_again_at_approval() {
    let artefact = ArtefactDecl {
        outputs: vec![unattended(ActionClass::Logistics, RmClass::AdminEntry)],
        ..ArtefactDecl::default()
    };
    let refused = approve(
        &artefact,
        &confirm(ActionClass::DischargeTransfer),
        &FixedSystems::default(),
        &FixedPlans::one(),
    );
    let Err(ApprovalRefused::Load(refused)) = refused else {
        panic!("expected a load refusal, got {refused:?}");
    };
    assert_eq!(
        refused.refusals[0].refusal,
        Refusal::DeniedUnattended(ActionClass::DischargeTransfer)
    );
}

#[test]
fn a_correction_to_another_allowed_class_changes_the_handling() {
    let artefact = ArtefactDecl {
        outputs: vec![OutputDecl {
            trigger: Trigger::PatientData,
            ..unattended(ActionClass::Score, RmClass::Observation)
        }],
        ..ArtefactDecl::default()
    };
    let approved = approve(
        &artefact,
        &confirm(ActionClass::ObservationNote),
        &FixedSystems::default(),
        &FixedPlans::one(),
    )
    .unwrap();
    assert_eq!(approved.report.outputs[0].handling, Handling::Proposal);
    assert!(approved.report.a2b().is_empty());
}

#[test]
fn every_output_needs_a_confirmed_class_and_no_other_is_named() {
    let confirmation = Confirmation {
        outputs: BTreeMap::from([("gt0009".to_owned(), ActionClass::Score)]),
        operations: BTreeMap::new(),
    };
    let refused = approve(
        &score_artefact(),
        &confirmation,
        &FixedSystems::default(),
        &FixedPlans::one(),
    );
    assert_eq!(
        refused,
        Err(ApprovalRefused::Classes(vec![
            ClassProblem::Unconfirmed("gt0002".to_owned()),
            ClassProblem::UnknownOutput("gt0009".to_owned()),
        ]))
    );
}

fn calling(call: &str) -> ArtefactDecl {
    ArtefactDecl {
        dispatches: vec![DispatchDecl {
            path: "/definition/task[1]".to_owned(),
            dispatch: Dispatch::SystemRequest {
                system_id: SYSTEM.to_owned(),
                call_name: call.to_owned(),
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
        &FixedPlans::one(),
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
        approve(
            &calling("notify"),
            &Confirmation::default(),
            &systems,
            &FixedPlans::one()
        ),
        Err(ApprovalRefused::Classes(vec![
            ClassProblem::OperationUnconfirmed {
                system_id: SYSTEM.to_owned(),
                call_name: "notify".to_owned(),
            }
        ]))
    );
    assert_eq!(
        approve(
            &calling("notify"),
            &operation(ActionClass::Score),
            &systems,
            &FixedPlans::one()
        ),
        Err(ApprovalRefused::Classes(vec![
            ClassProblem::OperationClassDiffers {
                system_id: SYSTEM.to_owned(),
                call_name: "notify".to_owned(),
                declared: ActionClass::Logistics,
                confirmed: ActionClass::Score,
            }
        ]))
    );
}

fn key(artefact: &str, template: &str) -> ProgramKey {
    ProgramKey {
        artefact: ContentHash::of(artefact.as_bytes()),
        templates: BTreeMap::from([(
            "ferrotask_test".to_owned(),
            ContentHash::of(template.as_bytes()),
        )]),
    }
}

fn request() -> GrantRequest {
    GrantRequest {
        key: key("artefact-1", "opt-1"),
        actions: BTreeSet::from([A2bAction::Score]),
        approver: "approver-test-1".to_owned(),
        clinical_approver: true,
        authors: vec![Author {
            name: "Author Test".to_owned(),
            identity: Some("author-test-1".to_owned()),
        }],
        uploader: "uploader-test-1".to_owned(),
        reason: "validated against the local score".to_owned(),
        risk_reference: "RISK-TEST-1".to_owned(),
        basis: BasisRequest {
            art22: Some(Art22Ground::B),
            art9: Some(Art9Ground::G),
            measures_reference: Some("MEASURES-TEST-1".to_owned()),
            assessment_reference: Some("DPIA-TEST-1".to_owned()),
        },
    }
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
    assert!(!grant.covers(&key("artefact-1", "opt-1"), A2bAction::WorklistPriority));
    assert_eq!(grant.basis().art22, Art22Ground::B);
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
    for art22 in [Art22Ground::A, Art22Ground::B, Art22Ground::C] {
        for art9 in [Art9Ground::A, Art9Ground::G] {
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
    let mut request = request();
    request.actions = BTreeSet::from([A2bAction::Score, A2bAction::WorklistPriority]);
    assert_eq!(
        problems(request),
        [GrantProblem::NotProduced(A2bAction::WorklistPriority)]
    );
    let mut empty = self::request();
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
