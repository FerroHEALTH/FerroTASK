// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The confirmation rule: each move's effect by its policy and its origin.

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
