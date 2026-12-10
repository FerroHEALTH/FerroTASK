// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The check at dispatch (`docs/architecture.md` sections 7.6 and 10.3) and
//! never-list item 8.

use ferrotask_engine::automation::class::ActionClass;
use ferrotask_engine::automation::dispatch::{
    Call, DispatchVerdict, Held, external_request, system_call,
};
use ferrotask_engine::automation::load::{CDR_AQL, GDL2_EVALUATE, Operation};
use ferrotask_engine::automation::trigger::{Firing, Trigger};

use crate::automation::SYSTEM;

fn operation(class: ActionClass) -> Operation {
    Operation {
        class,
        signature: "op(order_id: String)".to_owned(),
    }
}

fn verdict(
    approved: Option<&Operation>,
    current: Option<&Operation>,
    firing: Firing,
    trigger: Trigger,
) -> DispatchVerdict {
    system_call(&Call {
        system_id: SYSTEM,
        approved,
        current,
        firing,
        trigger,
    })
}

fn same(class: ActionClass, firing: Firing, trigger: Trigger) -> DispatchVerdict {
    let op = operation(class);
    verdict(Some(&op), Some(&op), firing, trigger)
}

#[test]
fn a_built_in_internal_read_runs_on_a_patient_data_trigger() {
    for system in [CDR_AQL, GDL2_EVALUATE] {
        let verdict = system_call(&Call {
            system_id: system,
            approved: None,
            current: None,
            firing: Firing::NonHuman,
            trigger: Trigger::PatientData,
        });
        assert_eq!(verdict, DispatchVerdict::Unattended, "{system}");
    }
}

#[test]
fn a_logistics_operation_on_a_workflow_trigger_is_called_unattended() {
    assert_eq!(
        same(ActionClass::Logistics, Firing::NonHuman, Trigger::Workflow),
        DispatchVerdict::Unattended
    );
}

#[test]
fn a_logistics_operation_fired_by_patient_data_becomes_a_proposal() {
    assert_eq!(
        same(
            ActionClass::Logistics,
            Firing::NonHuman,
            Trigger::PatientData
        ),
        DispatchVerdict::Propose
    );
}

#[test]
fn an_unattended_score_operation_makes_no_call() {
    assert_eq!(
        same(ActionClass::Score, Firing::NonHuman, Trigger::Workflow),
        DispatchVerdict::Propose
    );
}

#[test]
fn no_class_but_logistics_is_called_unattended() {
    for class in ActionClass::ALL
        .into_iter()
        .filter(|c| *c != ActionClass::Logistics)
    {
        for trigger in [Trigger::Workflow, Trigger::PatientData] {
            assert_eq!(
                same(class, Firing::NonHuman, trigger),
                DispatchVerdict::Propose,
                "{class}"
            );
        }
    }
}

#[test]
fn a_deny_listed_call_a_performer_fires_waits_for_their_confirmation() {
    for class in ActionClass::ALL.into_iter().filter(|c| c.is_denied()) {
        assert_eq!(
            same(class, Firing::Human, Trigger::Workflow),
            DispatchVerdict::ConfirmFirst,
            "{class}"
        );
    }
    assert_eq!(
        same(ActionClass::Logistics, Firing::Human, Trigger::PatientData),
        DispatchVerdict::AsPerformer
    );
}

#[test]
fn an_operation_removed_after_load_holds_the_task() {
    let op = operation(ActionClass::Logistics);
    assert_eq!(
        verdict(Some(&op), None, Firing::NonHuman, Trigger::Workflow),
        DispatchVerdict::Hold(Held::Missing)
    );
    assert_eq!(
        verdict(None, Some(&op), Firing::NonHuman, Trigger::Workflow),
        DispatchVerdict::Hold(Held::Unapproved)
    );
}

#[test]
fn an_operation_whose_class_changed_after_approval_makes_no_unattended_call() {
    let approved = operation(ActionClass::Logistics);
    let current = operation(ActionClass::Order);
    assert_eq!(
        verdict(
            Some(&approved),
            Some(&current),
            Firing::NonHuman,
            Trigger::Workflow
        ),
        DispatchVerdict::Hold(Held::ClassChanged {
            approved: ActionClass::Logistics,
            current: ActionClass::Order,
        })
    );
}

#[test]
fn an_operation_whose_signature_changed_holds_the_task() {
    let approved = operation(ActionClass::Logistics);
    let current = Operation {
        signature: "op(order_id: String, priority: Integer)".to_owned(),
        ..approved.clone()
    };
    assert_eq!(
        verdict(
            Some(&approved),
            Some(&current),
            Firing::NonHuman,
            Trigger::Workflow
        ),
        DispatchVerdict::Hold(Held::SignatureChanged)
    );
}

#[test]
fn an_external_request_is_held_when_its_endpoint_is_gone() {
    assert_eq!(external_request(true), DispatchVerdict::AsPerformer);
    assert_eq!(
        external_request(false),
        DispatchVerdict::Hold(Held::Missing)
    );
}
