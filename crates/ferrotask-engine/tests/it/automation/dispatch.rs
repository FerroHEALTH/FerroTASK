// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The check at dispatch (`docs/architecture.md` sections 7.6 and 10.3),
//! never-list item 8 and rule E30.

use ferrotask_engine::automation::dispatch::{Call, DispatchRefusal, DispatchVerdict, system_call};
use ferrotask_engine::automation::load::{CDR_AQL, Operation};
use ferrotask_engine::moves::confirmation::Effect;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;

use crate::automation::{ALL, SYSTEM};

fn operation(class: ActionClass) -> Operation {
    Operation {
        class,
        signature: "op(order_id: String)".to_owned(),
    }
}

fn verdict(
    approved: Option<&Operation>,
    current: Option<&Operation>,
    effect: Effect,
) -> DispatchVerdict {
    system_call(&Call {
        service: SYSTEM,
        approved,
        current,
        effect,
    })
}

fn same(class: ActionClass, effect: Effect) -> DispatchVerdict {
    let op = operation(class);
    verdict(Some(&op), Some(&op), effect)
}

#[test]
fn a_built_in_internal_read_runs_on_patient_data() {
    let verdict = system_call(&Call {
        service: CDR_AQL,
        approved: None,
        current: None,
        effect: Effect::Propose,
    });
    assert_eq!(verdict, DispatchVerdict::Send);
}

#[test]
fn a_logistics_operation_on_workflow_facts_is_sent() {
    assert_eq!(
        same(ActionClass::Logistics, Effect::AtOnce),
        DispatchVerdict::Send
    );
}

#[test]
fn a_logistics_operation_whose_arguments_rest_on_patient_data_is_proposed() {
    assert_eq!(
        same(ActionClass::Logistics, Effect::Propose),
        DispatchVerdict::Propose
    );
}

#[test]
fn a_score_operation_on_workflow_facts_needs_a_person() {
    assert_eq!(
        same(ActionClass::Score, Effect::AtOnce),
        DispatchVerdict::Refuse(DispatchRefusal::NeedsPerson)
    );
}

#[test]
fn no_class_but_logistics_is_sent_by_the_engine() {
    for class in ALL.into_iter().filter(|c| *c != ActionClass::Logistics) {
        let label = class.as_str().to_owned();
        assert_eq!(
            same(class.clone(), Effect::AtOnce),
            DispatchVerdict::Refuse(DispatchRefusal::NeedsPerson),
            "{label}"
        );
        assert_eq!(
            same(class, Effect::Propose),
            DispatchVerdict::Propose,
            "{label}"
        );
    }
}

#[test]
fn an_operation_removed_after_load_refuses_the_dispatch() {
    let op = operation(ActionClass::Logistics);
    assert_eq!(
        verdict(Some(&op), None, Effect::AtOnce),
        DispatchVerdict::Refuse(DispatchRefusal::Undeclared)
    );
    assert_eq!(
        verdict(None, Some(&op), Effect::AtOnce),
        DispatchVerdict::Refuse(DispatchRefusal::Unapproved)
    );
}

#[test]
fn an_operation_whose_class_changed_after_approval_is_not_sent() {
    let approved = operation(ActionClass::Logistics);
    let current = operation(ActionClass::Order);
    for effect in [Effect::AtOnce, Effect::Propose] {
        assert_eq!(
            verdict(Some(&approved), Some(&current), effect),
            DispatchVerdict::Refuse(DispatchRefusal::ClassChanged)
        );
    }
}

#[test]
fn an_operation_whose_signature_changed_refuses_the_dispatch() {
    let approved = operation(ActionClass::Logistics);
    let current = Operation {
        signature: "op(order_id: String, priority: Integer)".to_owned(),
        ..approved.clone()
    };
    assert_eq!(
        verdict(Some(&approved), Some(&current), Effect::AtOnce),
        DispatchVerdict::Refuse(DispatchRefusal::SignatureChanged)
    );
}

#[test]
fn each_refusal_is_coded_in_openehr_proc() {
    for (refusal, code) in [
        (DispatchRefusal::Undeclared, "operation_undeclared"),
        (DispatchRefusal::Unapproved, "operation_unapproved"),
        (DispatchRefusal::ClassChanged, "operation_class_changed"),
        (
            DispatchRefusal::SignatureChanged,
            "operation_signature_changed",
        ),
        (DispatchRefusal::NeedsPerson, "needs_person"),
        (
            DispatchRefusal::ArgumentsUnevaluable,
            "arguments_unevaluable",
        ),
    ] {
        let coded = refusal.coded();
        assert_eq!(coded.defining_code.code_string, code);
        assert_eq!(coded.defining_code.terminology_id.value, "openehr_proc");
    }
}
