// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load classification of `docs/architecture.md` section 10.3, with the
//! never-list items of section 10.4 the load can prove.

use ferrotask_engine::automation::class::{A2bAction, ActionClass, Never, RmClass};
use ferrotask_engine::automation::load::{
    ArtefactDecl, CDR_AQL, Dispatch, DispatchDecl, ExternalRef, GDL2_EVALUATE, HandlerDecl,
    HandlerEffect, Handling, LoadReport, Move, MoveDecl, OutputDecl, Refusal, Sink, WorklistTarget,
    classify,
};
use ferrotask_engine::automation::trigger::{Attendance, Firing, Trigger};

use crate::automation::{FixedPlans, FixedSystems, SYSTEM, refused, unattended};

fn load(
    artefact: &ArtefactDecl,
) -> Result<LoadReport, ferrotask_engine::automation::load::LoadRefused> {
    classify(artefact, &FixedSystems::default(), &FixedPlans::one())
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

fn worklist(targets: Vec<WorklistTarget>) -> OutputDecl {
    OutputDecl {
        sink: Sink::Worklist(targets),
        count: true,
        ..unattended(ActionClass::WorklistPriority, RmClass::Observation)
    }
}

fn review_target() -> WorklistTarget {
    WorklistTarget {
        plan: "plan.test".to_owned(),
        task: "task.review".to_owned(),
    }
}

#[test]
fn an_output_with_no_declared_class_is_refused_with_its_path() {
    let output = OutputDecl {
        declared: None,
        ..unattended(ActionClass::Logistics, RmClass::AdminEntry)
    };
    let refusals = refused(load(&outputs(vec![output])));
    assert_eq!(refusals.len(), 1);
    assert_eq!(refusals[0].path, "definition/data_bindings/gt0002");
    assert_eq!(refusals[0].refusal, Refusal::NoDeclaredClass);
}

#[test]
fn an_output_with_no_declared_class_is_refused_on_an_attended_path_too() {
    let output = OutputDecl {
        declared: None,
        attendance: Attendance::Attended,
        ..unattended(ActionClass::Logistics, RmClass::AdminEntry)
    };
    assert_eq!(one_refusal(output), [Refusal::NoDeclaredClass]);
}

#[test]
fn a_class_outside_the_closed_list_is_refused() {
    let output = OutputDecl {
        declared: Some("discharge".to_owned()),
        ..unattended(ActionClass::Logistics, RmClass::AdminEntry)
    };
    assert_eq!(
        one_refusal(output),
        [Refusal::UnknownClass("discharge".to_owned())]
    );
}

#[test]
fn every_deny_listed_class_is_refused_on_an_unattended_path() {
    for class in ActionClass::ALL.into_iter().filter(|c| c.is_denied()) {
        let refusals = one_refusal(unattended(class, RmClass::AdminEntry));
        assert_eq!(refusals, [Refusal::DeniedUnattended(class)], "{class}");
        assert_eq!(refusals[0].never(), Some(Never::UnattendedOrder));
    }
}

#[test]
fn an_unattended_discharge_written_as_an_admin_entry_is_refused_by_its_class() {
    let refusals = one_refusal(unattended(
        ActionClass::DischargeTransfer,
        RmClass::AdminEntry,
    ));
    assert_eq!(
        refusals,
        [Refusal::DeniedUnattended(ActionClass::DischargeTransfer)]
    );
}

#[test]
fn a_deny_listed_class_on_an_attended_path_reaches_a_person() {
    let output = OutputDecl {
        attendance: Attendance::Attended,
        ..unattended(ActionClass::Order, RmClass::Instruction)
    };
    assert_eq!(handling(output), Handling::Attended);
}

#[test]
fn an_instruction_or_action_on_an_unattended_path_is_refused() {
    for rm in [RmClass::Instruction, RmClass::Action] {
        let refusals = one_refusal(unattended(ActionClass::Logistics, rm));
        assert_eq!(refusals, [Refusal::OrderOrCareUnattended(rm)], "{rm:?}");
        assert_eq!(refusals[0].never(), Some(Never::UnattendedOrder));
    }
}

#[test]
fn an_unattended_order_as_an_instruction_meets_both_checks() {
    assert_eq!(
        one_refusal(unattended(ActionClass::Order, RmClass::Instruction)),
        [
            Refusal::DeniedUnattended(ActionClass::Order),
            Refusal::OrderOrCareUnattended(RmClass::Instruction),
        ]
    );
}

#[test]
fn a2b_admits_exactly_score_and_worklist_priority() {
    for class in ActionClass::ALL.into_iter().filter(|c| !c.is_denied()) {
        for rm in [
            RmClass::Observation,
            RmClass::Evaluation,
            RmClass::AdminEntry,
        ] {
            let output = if class == ActionClass::WorklistPriority {
                worklist(vec![review_target()])
            } else {
                OutputDecl {
                    trigger: Trigger::PatientData,
                    ..unattended(class, rm)
                }
            };
            let expected = match class {
                ActionClass::Score if rm != RmClass::AdminEntry => {
                    Handling::Grantable(A2bAction::Score)
                }
                ActionClass::WorklistPriority => Handling::Grantable(A2bAction::WorklistPriority),
                _ => Handling::Proposal,
            };
            assert_eq!(handling(output), expected, "{class} as {rm:?}");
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
fn an_output_naming_no_entry_class_fails_closed_to_a_proposal() {
    for class in [ActionClass::Score, ActionClass::Logistics] {
        let output = OutputDecl {
            sink: Sink::Cdr(None),
            ..unattended(class, RmClass::Observation)
        };
        assert_eq!(handling(output), Handling::Proposal, "{class}");
    }
}

#[test]
fn a_logistics_admin_entry_on_a_workflow_trigger_is_a1() {
    assert_eq!(
        handling(unattended(ActionClass::Logistics, RmClass::AdminEntry)),
        Handling::Logistics
    );
}

#[test]
fn a_logistics_output_triggered_by_patient_data_is_a_proposal() {
    let output = OutputDecl {
        trigger: Trigger::PatientData,
        ..unattended(ActionClass::Logistics, RmClass::AdminEntry)
    };
    assert_eq!(handling(output), Handling::Proposal);
}

#[test]
fn a_worklist_priority_output_on_its_targets_is_grantable() {
    let report = load(&outputs(vec![worklist(vec![review_target()])])).unwrap();
    assert_eq!(
        report.outputs[0].handling,
        Handling::Grantable(A2bAction::WorklistPriority)
    );
    assert_eq!(
        report.a2b().into_iter().collect::<Vec<_>>(),
        [A2bAction::WorklistPriority]
    );
}

#[test]
fn a_worklist_priority_output_with_no_target_is_refused() {
    assert_eq!(
        one_refusal(unattended(
            ActionClass::WorklistPriority,
            RmClass::Observation
        )),
        [Refusal::WorklistWithoutTarget]
    );
    assert_eq!(
        one_refusal(worklist(Vec::new())),
        [Refusal::WorklistWithoutTarget]
    );
}

#[test]
fn a_worklist_priority_target_its_plan_lacks_is_refused() {
    let target = WorklistTarget {
        plan: "plan.test".to_owned(),
        task: "task.absent".to_owned(),
    };
    assert_eq!(
        one_refusal(worklist(vec![target])),
        [Refusal::UnknownTarget {
            plan: "plan.test".to_owned(),
            task: "task.absent".to_owned(),
        }]
    );
}

#[test]
fn a_worklist_priority_output_that_is_not_a_count_is_refused() {
    let output = OutputDecl {
        count: false,
        ..worklist(vec![review_target()])
    };
    assert_eq!(one_refusal(output), [Refusal::WorklistNotCount]);
}

#[test]
fn worklist_targets_on_another_class_are_refused() {
    let output = OutputDecl {
        declared: Some("score".to_owned()),
        ..worklist(vec![review_target()])
    };
    assert_eq!(
        one_refusal(output),
        [Refusal::TargetsOnOtherClass(ActionClass::Score)]
    );
}

#[test]
fn every_refused_element_is_reported_at_once() {
    let artefact = ArtefactDecl {
        outputs: vec![
            unattended(ActionClass::DoseChange, RmClass::AdminEntry),
            OutputDecl {
                id: "gt0003".to_owned(),
                path: "definition/data_bindings/gt0003".to_owned(),
                declared: None,
                ..unattended(ActionClass::Logistics, RmClass::AdminEntry)
            },
        ],
        handlers: vec![HandlerDecl {
            path: "/definition/timer".to_owned(),
            firing: Firing::NonHuman,
            timeout: true,
            effect: HandlerEffect::Completes,
        }],
        ..ArtefactDecl::default()
    };
    let paths: Vec<_> = refused(load(&artefact))
        .into_iter()
        .map(|r| r.path)
        .collect();
    assert_eq!(
        paths,
        [
            "definition/data_bindings/gt0002",
            "definition/data_bindings/gt0003",
            "/definition/timer",
        ]
    );
}

fn dispatch(dispatch: Dispatch, trigger: Trigger) -> ArtefactDecl {
    ArtefactDecl {
        dispatches: vec![DispatchDecl {
            path: "/definition/task[1]".to_owned(),
            dispatch,
            trigger,
        }],
        ..ArtefactDecl::default()
    }
}

fn request(call: &str) -> Dispatch {
    Dispatch::SystemRequest {
        system_id: SYSTEM.to_owned(),
        call_name: call.to_owned(),
    }
}

fn call(call: &str, firing: Firing) -> Dispatch {
    Dispatch::SystemCall {
        system_id: SYSTEM.to_owned(),
        call_name: call.to_owned(),
        firing,
    }
}

fn dispatched(systems: &FixedSystems, artefact: &ArtefactDecl) -> Handling {
    classify(artefact, systems, &FixedPlans::one())
        .expect("the dispatch loads")
        .dispatches[0]
        .handling
}

#[test]
fn a_dispatch_to_an_undeclared_operation_is_refused_at_load() {
    for dispatch_kind in [
        request("notify"),
        call("notify", Firing::NonHuman),
        call("notify", Firing::Human),
    ] {
        let refusals = refused(load(&dispatch(dispatch_kind, Trigger::Workflow)));
        assert_eq!(
            refusals[0].refusal,
            Refusal::UndeclaredOperation {
                system_id: SYSTEM.to_owned(),
                call_name: "notify".to_owned(),
            }
        );
        assert_eq!(refusals[0].refusal.never(), Some(Never::UnattendedCall));
        assert_eq!(refusals[0].path, "/definition/task[1]");
    }
}

#[test]
fn an_external_request_with_no_configured_endpoint_is_refused() {
    let organisation = ExternalRef {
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
    for system in [CDR_AQL, GDL2_EVALUATE] {
        let artefact = dispatch(
            Dispatch::SystemRequest {
                system_id: system.to_owned(),
                call_name: "run".to_owned(),
            },
            Trigger::PatientData,
        );
        assert_eq!(
            dispatched(&FixedSystems::default(), &artefact),
            Handling::Logistics,
            "{system}"
        );
    }
}

#[test]
fn a_logistics_operation_on_a_workflow_trigger_is_called_unattended() {
    let systems = FixedSystems::default().with("notify", ActionClass::Logistics);
    let report = classify(
        &dispatch(request("notify"), Trigger::Workflow),
        &systems,
        &FixedPlans::one(),
    )
    .unwrap();
    assert_eq!(report.dispatches[0].handling, Handling::Logistics);
    let (system, call_name, operation) = report.dispatches[0].operation.clone().unwrap();
    assert_eq!((system.as_str(), call_name.as_str()), (SYSTEM, "notify"));
    assert_eq!(operation.class, ActionClass::Logistics);
}

#[test]
fn a_logistics_operation_fired_by_patient_data_becomes_a_proposal() {
    let systems = FixedSystems::default().with("notify", ActionClass::Logistics);
    for dispatch_kind in [request("notify"), call("notify", Firing::NonHuman)] {
        assert_eq!(
            dispatched(&systems, &dispatch(dispatch_kind, Trigger::PatientData)),
            Handling::Proposal
        );
    }
}

#[test]
fn an_unattended_call_of_any_class_but_logistics_becomes_a_proposal() {
    for class in ActionClass::ALL
        .into_iter()
        .filter(|c| *c != ActionClass::Logistics)
    {
        let systems = FixedSystems::default().with("op", class);
        for dispatch_kind in [request("op"), call("op", Firing::NonHuman)] {
            assert_eq!(
                dispatched(&systems, &dispatch(dispatch_kind, Trigger::Workflow)),
                Handling::Proposal,
                "{class}"
            );
        }
    }
}

#[test]
fn a_human_fired_system_call_is_attended_and_a_deny_listed_one_is_confirmed_first() {
    for class in ActionClass::ALL {
        let systems = FixedSystems::default().with("op", class);
        let expected = if class.is_denied() {
            Handling::ConfirmFirst
        } else {
            Handling::Attended
        };
        assert_eq!(
            dispatched(
                &systems,
                &dispatch(call("op", Firing::Human), Trigger::PatientData)
            ),
            expected,
            "{class}"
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

fn moved(action: Move) -> Handling {
    let artefact = ArtefactDecl {
        moves: vec![MoveDecl {
            path: "/definition".to_owned(),
            action,
        }],
        ..ArtefactDecl::default()
    };
    load(&artefact).unwrap().moves[0].handling
}

#[test]
fn an_enable_on_a_patient_data_precondition_is_a_proposal() {
    assert_eq!(
        moved(Move::Enable {
            trigger: Trigger::PatientData
        }),
        Handling::Proposal
    );
    assert_eq!(
        moved(Move::Enable {
            trigger: Trigger::Workflow
        }),
        Handling::Bookkeeping
    );
}

#[test]
fn activating_a_plan_from_patient_data_is_a_proposal() {
    assert_eq!(
        moved(Move::Activate {
            firing: Firing::NonHuman,
            trigger: Trigger::PatientData
        }),
        Handling::Proposal
    );
    assert_eq!(
        moved(Move::Activate {
            firing: Firing::Human,
            trigger: Trigger::PatientData
        }),
        Handling::Bookkeeping
    );
}

#[test]
fn a_resume_patient_data_can_steer_is_a_proposal_whatever_fires_it() {
    for firing in [Firing::Human, Firing::NonHuman] {
        assert_eq!(
            moved(Move::Resume {
                firing,
                steered_by: Trigger::PatientData
            }),
            Handling::Proposal,
            "{firing:?}"
        );
    }
    assert_eq!(
        moved(Move::Resume {
            firing: Firing::NonHuman,
            steered_by: Trigger::Workflow
        }),
        Handling::Logistics
    );
    assert_eq!(
        moved(Move::Resume {
            firing: Firing::Human,
            steered_by: Trigger::Workflow
        }),
        Handling::Attended
    );
}

#[test]
fn a_branch_decision_on_patient_values_is_a_proposal_unless_a_performer_makes_it() {
    assert_eq!(
        moved(Move::Decide {
            firing: Firing::NonHuman,
            trigger: Trigger::PatientData
        }),
        Handling::Proposal
    );
    assert_eq!(
        moved(Move::Decide {
            firing: Firing::NonHuman,
            trigger: Trigger::Workflow
        }),
        Handling::Logistics
    );
    assert_eq!(
        moved(Move::Decide {
            firing: Firing::Human,
            trigger: Trigger::PatientData
        }),
        Handling::Attended
    );
}

fn handler(firing: Firing, timeout: bool, effect: HandlerEffect) -> ArtefactDecl {
    ArtefactDecl {
        handlers: vec![HandlerDecl {
            path: "/definition/task[1]/wait".to_owned(),
            firing,
            timeout,
            effect,
        }],
        ..ArtefactDecl::default()
    }
}

#[test]
fn a_timeout_handler_naming_completed_is_refused() {
    let refusals = refused(load(&handler(
        Firing::NonHuman,
        true,
        HandlerEffect::Completes,
    )));
    assert_eq!(refusals[0].refusal, Refusal::TimeoutCompletes);
    assert_eq!(
        refusals[0].refusal.never(),
        Some(Never::CompletionByTimeout)
    );
    assert!(load(&handler(Firing::NonHuman, true, HandlerEffect::Other)).is_ok());
}

#[test]
fn a_callback_or_system_notification_handler_naming_cancelled_is_refused() {
    let refusals = refused(load(&handler(
        Firing::NonHuman,
        false,
        HandlerEffect::Cancels,
    )));
    assert_eq!(refusals[0].refusal, Refusal::NonHumanCancel);
    assert_eq!(refusals[0].refusal.never(), Some(Never::UnattendedCancel));
}

#[test]
fn a_manual_notification_handler_may_name_cancelled() {
    assert!(load(&handler(Firing::Human, false, HandlerEffect::Cancels)).is_ok());
}
