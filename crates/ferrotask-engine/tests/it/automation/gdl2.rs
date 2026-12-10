// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A compiled GDL2 guideline read for the policy (`docs/architecture.md`
//! section 10.1) and classified at load.

use std::collections::BTreeMap;
use std::future::Future;

use ferrotask_engine::automation::class::{A2bAction, RmClass};
use ferrotask_engine::automation::gdl2::outputs;
use ferrotask_engine::automation::load::{
    ArtefactDecl, Handling, Refusal, Sink, WorklistTarget, classify,
};
use ferrotask_engine::automation::manifest::{DeclaredOutput, Manifest};
use ferrotask_engine::automation::run::{A2bCheck, A2bVerdict, Deployment, HeldGrant, authorise};
use ferrotask_engine::automation::trigger::{Attendance, Trigger};
use ferrotask_engine::decision::digest::{DigestKey, KeyRing};
use ferrotask_engine::decision::{
    Actor, ArtefactRef, Automation, AutomationClass, InputState, Outcome, Snapshots,
};
use ferrotask_engine::gdl2::evaluate::{
    DataPort, ElementValue, Entry, Evaluated, Evaluation, OutputData, Read, evaluate,
};
use ferrotask_engine::gdl2::program::{
    Assign, Constant, Expr, Program, ReadPlan, Relation, Rule, Statement,
};
use ferrotask_engine::halt::Halts;
use ferrotask_testkit::terminology::FixtureTerminology;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use openehr_rm::v1_1::data_types::basic::data_value::DataValue;

use crate::automation::{FixedPlans, FixedSystems, grant_on, refused};
use crate::gdl2::build::{COUNT, Gdl, QUANTITY, SCORE, compiled, dv_quantity};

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

/// A data port that answers every read with one fixed result.
#[derive(Debug, Clone)]
struct Data(Read);

#[derive(Debug, thiserror::Error)]
#[error("the fixture read failed")]
struct ReadFailed;

impl DataPort for Data {
    type Error = ReadFailed;

    fn read(
        &self,
        _ehr_id: &str,
        _plan: &ReadPlan,
    ) -> impl Future<Output = Result<Read, ReadFailed>> + Send {
        std::future::ready(Ok(self.0.clone()))
    }
}

/// Evaluates `program` with every read answered by `read`.
async fn evaluated(program: &Program, read: Read) -> Evaluated {
    let keys = KeyRing::new(DigestKey::new("k1", &[7u8; 32]).unwrap());
    let instant = Timestamp::from_second(1_765_324_800)
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC);
    evaluate(
        Evaluation {
            program,
            artefact: ArtefactRef {
                id: "ferrotask_test".to_owned(),
                version_label: "v1".to_owned(),
                content_hash: program.key.artefact.as_str().to_owned(),
            },
            ehr_id: "ehr-under-test",
            instant: &instant,
            keys: &keys,
            snapshots: Snapshots::Off,
            automation: Automation {
                class: AutomationClass::A2a,
                grant: None,
            },
            actor: Actor::Process {
                process: "deployment-trigger".to_owned(),
                approver: "approver-test-1".to_owned(),
            },
            halts: &NO_HALTS,
        },
        &Data(read),
        &FixtureTerminology::new(),
    )
    .await
    .expect("the evaluation completes")
}

fn quantity_entry() -> Entry {
    let value = DataValue::DvQuantity(dv_quantity(5.0, "mmol/L"));
    Entry {
        composition_version_uid: "a1::ferroehr.test::1".to_owned(),
        elements: BTreeMap::from([(
            QUANTITY.to_owned(),
            ElementValue {
                canonical: serde_json::to_vec(&value).unwrap(),
                value: Some(value),
                null_flavor: None,
            },
        )]),
    }
}

/// Runs the A2b check of a score output of `program` evaluated over `read`.
async fn score_check(program: &Program, read: Read) -> (Evaluated, A2bVerdict) {
    let mut evaluated = evaluated(program, read).await;
    let grant = HeldGrant {
        id: "grant-7".to_owned(),
        grant: grant_on(program.key.clone(), &[A2bAction::Score]),
    };
    let verdict = authorise(
        &A2bCheck {
            action: A2bAction::Score,
            key: &program.key,
            grant: Some(&grant),
            deployment: Deployment {
                unattended_clinical: true,
                cdr_binds_system_caller: true,
            },
            inputs: &evaluated.inputs,
        },
        &mut evaluated.record,
    );
    (evaluated, verdict)
}

#[tokio::test]
async fn an_evaluation_reports_each_input_binding_present_absent_or_unknown() {
    let program = program(&scored()).await;
    for (read, state) in [
        (Read::Entries(vec![quantity_entry()]), InputState::Present),
        (Read::Entries(Vec::new()), InputState::Absent),
        (Read::NotAvailable, InputState::Absent),
        (Read::Unknown, InputState::Unknown),
    ] {
        let evaluated = evaluated(&program, read).await;
        assert_eq!(
            evaluated.inputs,
            BTreeMap::from([("gt0001".to_owned(), state)])
        );
    }
}

#[tokio::test]
async fn an_entry_with_no_value_at_a_bound_path_is_absent() {
    let program = program(&scored()).await;
    let mut entry = quantity_entry();
    entry.elements.clear();
    let evaluated = evaluated(&program, Read::Entries(vec![entry])).await;
    assert_eq!(evaluated.inputs["gt0001"], InputState::Absent);
}

#[tokio::test]
async fn an_a2b_score_with_every_input_present_applies() {
    let program = program(&scored()).await;
    let (evaluated, verdict) = score_check(&program, Read::Entries(vec![quantity_entry()])).await;
    assert!(matches!(verdict, A2bVerdict::Apply(_)), "{verdict:?}");
    assert_eq!(evaluated.record.withheld_by, Vec::<String>::new());
}

#[tokio::test]
async fn an_a2b_output_with_an_absent_or_unknown_input_commits_nothing_and_names_it() {
    let program = program(&scored()).await;
    for read in [Read::Entries(Vec::new()), Read::Unknown] {
        let (evaluated, verdict) = score_check(&program, read).await;
        assert_eq!(
            verdict,
            A2bVerdict::Withhold {
                bindings: vec!["gt0001".to_owned()]
            }
        );
        assert_eq!(evaluated.record.withheld_by, ["gt0001"]);
        assert_eq!(evaluated.record.automation.grant, None);
    }
}

#[tokio::test]
async fn a_rule_branching_on_null_over_an_absent_input_fires_and_nothing_is_committed() {
    let mut program = program(&scored()).await;
    program.rules.push(Rule {
        id: "gt0100".to_owned(),
        priority: 1,
        when: Some(vec![Expr::Relation {
            operator: Relation::Equal,
            left: Box::new(Expr::Variable {
                code: "gt0010".to_owned(),
                attribute: None,
            }),
            right: Box::new(Expr::Null),
        }]),
        then: vec![Statement::Assign(Box::new(Assign {
            variable: "gt0020".to_owned(),
            attribute: None,
            expression: Expr::Constant {
                value: Constant::Quantity(dv_quantity(1.0, "1")),
            },
        }))],
    });
    let (evaluated, verdict) = score_check(&program, Read::Entries(Vec::new())).await;
    let fired = evaluated
        .record
        .rules
        .iter()
        .find(|r| r.rule == "gt0100")
        .map(|r| r.outcome);
    assert_eq!(fired, Some(Outcome::Fired));
    assert!(
        evaluated
            .outputs
            .iter()
            .any(|o| o.element == "gt0020" && matches!(o.data, OutputData::Known(_))),
        "the rule assigned the output"
    );
    assert_eq!(
        verdict,
        A2bVerdict::Withhold {
            bindings: vec!["gt0001".to_owned()]
        }
    );
}

/// No switch is on.
static NO_HALTS: Halts = Halts::none();
