// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load classification of `docs/architecture.md` section 10.3, with the
//! never-list items of section 10.4 the load can prove: the outputs of a
//! CDS 3.0.0 decision module by the action class each carries (master03,
//! master09) and the dispatches of PROC 2.0.0 dispatch tasks.

use ferrotask_engine::automation::class::{A2bAction, Never, RmClass};
use ferrotask_engine::automation::load::{
    ArtefactDecl, CDR_AQL, Dispatch, DispatchDecl, Handling, LoadReport, Organisation, OutputDecl,
    Refusal, Sink, classify,
};
use ferrotask_engine::automation::trigger::{Attendance, Firing, Trigger};
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;

use crate::automation::{ALL, FixedSystems, NEVER_UNATTENDED, SYSTEM, refused, unattended};

fn load(
    artefact: &ArtefactDecl,
) -> Result<LoadReport, ferrotask_engine::automation::load::LoadRefused> {
    classify(artefact, &FixedSystems::default())
}

fn outputs(outputs: Vec<OutputDecl>) -> ArtefactDecl {
    ArtefactDecl {
        outputs,
        ..ArtefactDecl::default()
    }
}

fn one_refusal(output: OutputDecl) -> Vec<Refusal> {
    refused(load(&outputs(vec![output])))
        .into_iter()
        .map(|r| r.refusal)
        .collect()
}

fn handling(output: OutputDecl) -> Handling {
    load(&outputs(vec![output]))
        .expect("the output loads")
        .outputs[0]
        .handling
}

fn worklist() -> OutputDecl {
    OutputDecl {
        sink: Sink::Worklist,
        priority_code: true,
        ..unattended(ActionClass::WorklistPriority, RmClass::Observation)
    }
}

#[test]
fn a_class_outside_the_closed_list_is_refused_with_its_path() {
    let output = OutputDecl {
        class: ActionClass::from_wire("discharge"),
        ..unattended(ActionClass::Logistics, RmClass::AdminEntry)
    };
    let refusals = refused(load(&outputs(vec![output])));
    assert_eq!(refusals.len(), 1);
    assert_eq!(refusals[0].path, "/outputs/0");
    assert_eq!(
        refusals[0].refusal,
        Refusal::UnknownClass("discharge".to_owned())
    );
}

#[test]
fn every_never_unattended_class_is_refused_on_an_unattended_path() {
    for class in NEVER_UNATTENDED {
        let refusals = one_refusal(unattended(class.clone(), RmClass::AdminEntry));
        assert_eq!(
            refusals,
            [Refusal::DeniedUnattended(class.as_str().to_owned())],
            "{}",
            class.as_str()
        );
        assert_eq!(refusals[0].never(), Some(Never::UnattendedOrder));
    }
}

#[test]
fn an_unattended_discharge_written_as_an_admin_entry_is_refused_by_its_class() {
    assert_eq!(
        one_refusal(unattended(
            ActionClass::DischargeTransfer,
            RmClass::AdminEntry,
        )),
        [Refusal::DeniedUnattended("discharge_transfer".to_owned())]
    );
}

#[test]
fn a_never_unattended_class_on_an_attended_path_reaches_a_person() {
    let output = OutputDecl {
        attendance: Attendance::Attended,
        ..unattended(ActionClass::Order, RmClass::Instruction)
    };
    assert_eq!(handling(output), Handling::Attended);
}

#[test]
fn an_instruction_or_action_on_an_unattended_path_is_refused() {
    for rm in [RmClass::Instruction, RmClass::Action] {
        let refusals = one_refusal(unattended(ActionClass::ObservationNote, rm));
        assert_eq!(refusals, [Refusal::OrderOrCareUnattended(rm)], "{rm:?}");
        assert_eq!(refusals[0].never(), Some(Never::UnattendedOrder));
    }
}

#[test]
fn an_unattended_order_as_an_instruction_meets_both_checks() {
    assert_eq!(
        one_refusal(unattended(ActionClass::Order, RmClass::Instruction)),
        [
            Refusal::DeniedUnattended("order".to_owned()),
            Refusal::OrderOrCareUnattended(RmClass::Instruction),
        ]
    );
}

// NOTE: CDS 3.0.0 draft master03, "What may run without a person": exactly a score committed and a priority applied.
#[test]
fn a2b_admits_exactly_score_and_worklist_priority() {
    for class in ALL.into_iter().filter(|c| !NEVER_UNATTENDED.contains(c)) {
        for rm in [
            RmClass::Observation,
            RmClass::Evaluation,
            RmClass::AdminEntry,
        ] {
            let output = if class == ActionClass::WorklistPriority {
                worklist()
            } else {
                OutputDecl {
                    trigger: Trigger::PatientData,
                    ..unattended(class.clone(), rm)
                }
            };
            let expected = match class {
                ActionClass::Score if rm != RmClass::AdminEntry => {
                    Handling::Grantable(A2bAction::Score)
                }
                ActionClass::WorklistPriority => Handling::Grantable(A2bAction::WorklistPriority),
                _ => Handling::Proposal,
            };
            assert_eq!(handling(output), expected, "{} as {rm:?}", class.as_str());
        }
    }
}

#[test]
fn a_score_committed_as_an_admin_entry_fails_closed_to_a_proposal() {
    assert_eq!(
        handling(unattended(ActionClass::Score, RmClass::AdminEntry)),
        Handling::Proposal
    );
}

#[test]
fn a_score_naming_no_entry_class_fails_closed_to_a_proposal() {
    let output = OutputDecl {
        sink: Sink::Cdr(None),
        ..unattended(ActionClass::Score, RmClass::Observation)
    };
    assert_eq!(handling(output), Handling::Proposal);
}

#[test]
fn a_logistics_output_of_a_module_reaches_a_person_whatever_its_trigger() {
    for trigger in [Trigger::Workflow, Trigger::PatientData] {
        let output = OutputDecl {
            trigger,
            ..unattended(ActionClass::Logistics, RmClass::AdminEntry)
        };
        assert_eq!(handling(output), Handling::Proposal, "{trigger:?}");
    }
}

#[test]
fn a_worklist_priority_output_is_grantable() {
    let report = load(&outputs(vec![worklist()])).unwrap();
    assert_eq!(
        report.outputs[0].handling,
        Handling::Grantable(A2bAction::WorklistPriority)
    );
    assert_eq!(
        report.a2b().into_iter().collect::<Vec<_>>(),
        [A2bAction::WorklistPriority]
    );
}

// NOTE: CDS 3.0.0 draft master09, Priority_class: no rm_class, no target, a task priority code.
#[test]
fn a_worklist_priority_output_with_an_rm_class_or_a_target_is_refused() {
    for rm in [None, Some(RmClass::Observation)] {
        let output = OutputDecl {
            sink: Sink::Cdr(rm),
            ..worklist()
        };
        assert_eq!(one_refusal(output), [Refusal::WorklistToCdr], "{rm:?}");
    }
}

#[test]
fn a_worklist_priority_output_that_is_no_task_priority_code_is_refused() {
    let output = OutputDecl {
        priority_code: false,
        ..worklist()
    };
    assert_eq!(one_refusal(output), [Refusal::WorklistNotPriorityCode]);
}

#[test]
fn an_output_of_another_class_bound_to_the_worklist_is_refused() {
    let output = OutputDecl {
        class: ActionClass::Score,
        ..worklist()
    };
    assert_eq!(
        one_refusal(output),
        [Refusal::WorklistOfOtherClass("score".to_owned())]
    );
}

#[test]
fn every_refused_element_is_reported_at_once() {
    let artefact = ArtefactDecl {
        outputs: vec![
            unattended(ActionClass::DoseChange, RmClass::AdminEntry),
            OutputDecl {
                id: "review_priority".to_owned(),
                path: "/outputs/1".to_owned(),
                priority_code: false,
                ..worklist()
            },
        ],
        dispatches: vec![DispatchDecl {
            path: "/definition/tasks/2".to_owned(),
            dispatch: request("notify", Firing::NonHuman),
            trigger: Trigger::Workflow,
        }],
    };
    let paths: Vec<_> = refused(load(&artefact))
        .into_iter()
        .map(|r| r.path)
        .collect();
    assert_eq!(paths, ["/outputs/0", "/outputs/1", "/definition/tasks/2"]);
}

fn dispatch(dispatch: Dispatch, trigger: Trigger) -> ArtefactDecl {
    ArtefactDecl {
        dispatches: vec![DispatchDecl {
            path: "/definition/tasks/1".to_owned(),
            dispatch,
            trigger,
        }],
        ..ArtefactDecl::default()
    }
}

fn request(operation: &str, firing: Firing) -> Dispatch {
    Dispatch::SystemRequest {
        service: SYSTEM.to_owned(),
        operation: operation.to_owned(),
        firing,
    }
}

fn dispatched(systems: &FixedSystems, artefact: &ArtefactDecl) -> Handling {
    classify(artefact, systems)
        .expect("the dispatch loads")
        .dispatches[0]
        .handling
}

#[test]
fn a_dispatch_to_an_undeclared_operation_is_refused_at_load() {
    for firing in [Firing::NonHuman, Firing::Human] {
        let refusals = refused(load(&dispatch(
            request("notify", firing),
            Trigger::Workflow,
        )));
        assert_eq!(
            refusals[0].refusal,
            Refusal::UndeclaredOperation {
                service: SYSTEM.to_owned(),
                operation: "notify".to_owned(),
            }
        );
        assert_eq!(refusals[0].refusal.never(), Some(Never::UnattendedCall));
        assert_eq!(refusals[0].path, "/definition/tasks/1");
    }
}

#[test]
fn an_external_request_with_no_configured_endpoint_is_refused() {
    let organisation = Organisation {
        namespace: "org.test".to_owned(),
        id: "lab-1".to_owned(),
    };
    for named in [None, Some(organisation.clone())] {
        let refusals = refused(load(&dispatch(
            Dispatch::ExternalRequest {
                organisation: named,
            },
            Trigger::Workflow,
        )));
        assert_eq!(refusals[0].refusal, Refusal::UnconfiguredEndpoint);
    }
    let systems = FixedSystems {
        endpoints: [organisation.clone()].into(),
        ..FixedSystems::default()
    };
    let artefact = dispatch(
        Dispatch::ExternalRequest {
            organisation: Some(organisation),
        },
        Trigger::PatientData,
    );
    assert_eq!(dispatched(&systems, &artefact), Handling::Manual);
}

#[test]
fn a_built_in_internal_read_runs_on_any_trigger_with_no_proposal() {
    let artefact = dispatch(
        Dispatch::SystemRequest {
            service: CDR_AQL.to_owned(),
            operation: "run".to_owned(),
            firing: Firing::NonHuman,
        },
        Trigger::PatientData,
    );
    assert_eq!(
        dispatched(&FixedSystems::default(), &artefact),
        Handling::Logistics
    );
}

#[test]
fn a_logistics_operation_on_a_workflow_trigger_is_called_unattended() {
    let systems = FixedSystems::default().with("notify", ActionClass::Logistics);
    let report = classify(
        &dispatch(request("notify", Firing::NonHuman), Trigger::Workflow),
        &systems,
    )
    .unwrap();
    assert_eq!(report.dispatches[0].handling, Handling::Logistics);
    let (service, operation, declared) = report.dispatches[0].operation.clone().unwrap();
    assert_eq!((service.as_str(), operation.as_str()), (SYSTEM, "notify"));
    assert_eq!(declared.class, ActionClass::Logistics);
}

#[test]
fn a_logistics_operation_fired_by_patient_data_becomes_a_proposal() {
    let systems = FixedSystems::default().with("notify", ActionClass::Logistics);
    assert_eq!(
        dispatched(
            &systems,
            &dispatch(request("notify", Firing::NonHuman), Trigger::PatientData)
        ),
        Handling::Proposal
    );
}

#[test]
fn an_unattended_call_of_any_class_but_logistics_becomes_a_proposal() {
    for class in ALL.into_iter().filter(|c| *c != ActionClass::Logistics) {
        let label = class.as_str().to_owned();
        let systems = FixedSystems::default().with("op", class);
        assert_eq!(
            dispatched(
                &systems,
                &dispatch(request("op", Firing::NonHuman), Trigger::Workflow)
            ),
            Handling::Proposal,
            "{label}"
        );
    }
}

#[test]
fn a_performer_dispatching_a_system_request_task_acts_as_themself() {
    for class in ALL {
        let label = class.as_str().to_owned();
        let systems = FixedSystems::default().with("op", class);
        assert_eq!(
            dispatched(
                &systems,
                &dispatch(request("op", Firing::Human), Trigger::PatientData)
            ),
            Handling::Attended,
            "{label}"
        );
    }
}

#[test]
fn a_hand_off_is_dispatched_unattended() {
    assert_eq!(
        dispatched(
            &FixedSystems::default(),
            &dispatch(Dispatch::HandOff, Trigger::Workflow)
        ),
        Handling::Logistics
    );
}
