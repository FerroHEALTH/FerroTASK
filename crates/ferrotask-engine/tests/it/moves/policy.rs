// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The confirmation rule at load: each move's policy and what a deployment allows.

use super::*;

#[test]
fn a_move_from_workflow_facts_takes_effect_at_once() {
    assert_eq!(
        Ok(Effect::AtOnce),
        effect(&ConfirmationPolicy::Required, Origin::Workflow)
    );
}

#[test]
fn a_patient_derived_move_is_proposed_by_default() {
    assert_eq!(
        Ok(Effect::Propose),
        effect(&ConfirmationPolicy::Required, Origin::Patient)
    );
}

#[test]
fn a_patient_derived_move_under_none_takes_effect_at_once() {
    assert_eq!(
        Ok(Effect::AtOnce),
        effect(&ConfirmationPolicy::None, Origin::Patient)
    );
}

#[test]
fn a_policy_outside_its_set_is_refused() {
    assert_eq!(
        Err(PolicyRefusal::NotAPolicy("sometimes".to_owned())),
        effect(
            &ConfirmationPolicy::Other("sometimes".to_owned()),
            Origin::Workflow
        )
    );
}

#[test]
fn none_on_a_patient_derived_move_is_refused_where_the_deployment_does_not_allow_it() {
    assert_eq!(
        Err(PolicyRefusal::UnconfirmedPatientMove),
        admit(
            &ConfirmationPolicy::None,
            Origin::Patient,
            Unconfirmed::Refused
        )
    );
}

#[test]
fn none_on_a_patient_derived_move_loads_where_the_deployment_allows_it() {
    assert_eq!(
        Ok(Effect::AtOnce),
        admit(
            &ConfirmationPolicy::None,
            Origin::Patient,
            Unconfirmed::Allowed
        )
    );
}

#[test]
fn none_on_a_workflow_move_loads_under_any_deployment() {
    assert_eq!(
        Ok(Effect::AtOnce),
        admit(
            &ConfirmationPolicy::None,
            Origin::Workflow,
            Unconfirmed::Refused
        )
    );
}

#[test]
fn a_deployment_refuses_unconfirmed_patient_moves_unless_set() {
    assert_eq!(Unconfirmed::Refused, Unconfirmed::default());
}

// Making a proposal.
