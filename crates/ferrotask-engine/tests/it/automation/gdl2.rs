// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A compiled GDL2 guideline read for the policy (`docs/architecture.md`
//! section 10.1) and classified at load.

use std::collections::BTreeMap;

use ferrotask_engine::automation::class::{A2bAction, RmClass};
use ferrotask_engine::automation::gdl2::outputs;
use ferrotask_engine::automation::load::{
    ArtefactDecl, Handling, Refusal, Sink, WorklistTarget, classify,
};
use ferrotask_engine::automation::manifest::{DeclaredOutput, Manifest};
use ferrotask_engine::automation::trigger::{Attendance, Trigger};
use ferrotask_engine::gdl2::program::Program;

use crate::automation::{FixedPlans, FixedSystems, refused};
use crate::gdl2::build::{COUNT, Gdl, QUANTITY, SCORE, compiled};

async fn program(gdl: &Gdl) -> Program {
    compiled(gdl).await.expect("the guideline compiles")
}

fn declared(class: &str, targets: Vec<WorklistTarget>) -> DeclaredOutput {
    DeclaredOutput {
        class: class.to_owned(),
        targets,
    }
}

fn manifest(entries: &[(&str, DeclaredOutput)]) -> Manifest {
    Manifest {
        outputs: entries
            .iter()
            .map(|(id, d)| ((*id).to_owned(), d.clone()))
            .collect::<BTreeMap<_, _>>(),
    }
}

fn target() -> WorklistTarget {
    WorklistTarget {
        plan: "plan.test".to_owned(),
        task: "task.review".to_owned(),
    }
}

fn scored() -> Gdl {
    Gdl::new()
        .input("gt0001", &[("gt0010", QUANTITY)])
        .output("gt0002", &[("gt0020", SCORE)])
}

#[tokio::test]
async fn an_output_binding_commits_the_entry_class_its_model_id_names() {
    let program = program(&scored()).await;
    let decls = outputs(
        &program,
        &manifest(&[("gt0002", declared("score", Vec::new()))]),
        Attendance::Unattended,
        Trigger::Workflow,
    )
    .unwrap();
    assert_eq!(decls.len(), 1);
    assert_eq!(decls[0].id, "gt0002");
    assert_eq!(decls[0].sink, Sink::Cdr(Some(RmClass::Observation)));
    assert_eq!(decls[0].declared.as_deref(), Some("score"));
}

#[tokio::test]
async fn a_guideline_binding_an_input_is_triggered_by_patient_data() {
    let program = program(&scored()).await;
    let decls = outputs(
        &program,
        &Manifest::default(),
        Attendance::Unattended,
        Trigger::Workflow,
    )
    .unwrap();
    assert_eq!(decls[0].trigger, Trigger::PatientData);
    let no_input = program_without_inputs().await;
    let decls = outputs(
        &no_input,
        &Manifest::default(),
        Attendance::Unattended,
        Trigger::Workflow,
    )
    .unwrap();
    assert_eq!(decls[0].trigger, Trigger::Workflow);
}

async fn program_without_inputs() -> Program {
    program(&Gdl::new().output("gt0002", &[("gt0020", SCORE)])).await
}

#[tokio::test]
async fn an_unattended_score_output_loads_as_grantable() {
    let program = program(&scored()).await;
    let artefact = ArtefactDecl {
        outputs: outputs(
            &program,
            &manifest(&[("gt0002", declared("score", Vec::new()))]),
            Attendance::Unattended,
            Trigger::Workflow,
        )
        .unwrap(),
        ..ArtefactDecl::default()
    };
    let report = classify(&artefact, &FixedSystems::default(), &FixedPlans::one()).unwrap();
    assert_eq!(
        report.outputs[0].handling,
        Handling::Grantable(A2bAction::Score)
    );
}

#[tokio::test]
async fn an_output_the_manifest_leaves_out_is_refused_at_load() {
    let program = program(&scored()).await;
    let artefact = ArtefactDecl {
        outputs: outputs(
            &program,
            &Manifest::default(),
            Attendance::Unattended,
            Trigger::Workflow,
        )
        .unwrap(),
        ..ArtefactDecl::default()
    };
    let refusals = refused(classify(
        &artefact,
        &FixedSystems::default(),
        &FixedPlans::one(),
    ));
    assert_eq!(refusals[0].refusal, Refusal::NoDeclaredClass);
    assert_eq!(refusals[0].path, "definition/data_bindings/gt0002");
}

#[tokio::test]
async fn a_manifest_entry_for_no_output_binding_is_refused() {
    let program = program(&scored()).await;
    let refusals = refused(outputs(
        &program,
        &manifest(&[("gt0001", declared("score", Vec::new()))]),
        Attendance::Unattended,
        Trigger::Workflow,
    ));
    assert_eq!(refusals[0].refusal, Refusal::NoSuchOutput);
    assert_eq!(refusals[0].path, "definition/data_bindings/gt0001");
}

#[tokio::test]
async fn a_worklist_priority_count_output_with_targets_goes_to_the_worklist() {
    let program = program(
        &Gdl::new()
            .input("gt0001", &[("gt0010", QUANTITY)])
            .output("gt0002", &[("gt0020", COUNT)]),
    )
    .await;
    let decls = outputs(
        &program,
        &manifest(&[("gt0002", declared("worklist_priority", vec![target()]))]),
        Attendance::Unattended,
        Trigger::Workflow,
    )
    .unwrap();
    assert_eq!(decls[0].sink, Sink::Worklist(vec![target()]));
    assert!(decls[0].count);
    let report = classify(
        &ArtefactDecl {
            outputs: decls,
            ..ArtefactDecl::default()
        },
        &FixedSystems::default(),
        &FixedPlans::one(),
    )
    .unwrap();
    assert_eq!(
        report.outputs[0].handling,
        Handling::Grantable(A2bAction::WorklistPriority)
    );
}

#[tokio::test]
async fn a_worklist_priority_output_that_is_no_count_is_refused() {
    let program = program(&scored()).await;
    let decls = outputs(
        &program,
        &manifest(&[("gt0002", declared("worklist_priority", vec![target()]))]),
        Attendance::Unattended,
        Trigger::Workflow,
    )
    .unwrap();
    assert!(!decls[0].count);
    let refusals = refused(classify(
        &ArtefactDecl {
            outputs: decls,
            ..ArtefactDecl::default()
        },
        &FixedSystems::default(),
        &FixedPlans::one(),
    ));
    assert_eq!(refusals[0].refusal, Refusal::WorklistNotCount);
}
