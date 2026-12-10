// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The run-time checks of `docs/architecture.md` section 10.3: an A2b action
//! with and without each of its conditions, the read-time priority check,
//! engine moves and cancellations (section 10.4 items 6 and 7).

use std::collections::BTreeMap;

use ferrotask_engine::automation::class::{A2bAction, Never};
use ferrotask_engine::automation::load::{Handling, Move, move_handling};
use ferrotask_engine::automation::run::{
    A2bCheck, A2bVerdict, CancelVerdict, Cancellation, Deployment, HeldGrant, PriorityRead, Unmet,
    authorise, cancellation, priority_applies,
};
use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_engine::decision::{AutomationClass, InputState};

use crate::automation::{grant_on, key, record};

const ON: Deployment = Deployment {
    unattended_clinical: true,
    cdr_binds_system_caller: true,
};

fn present() -> BTreeMap<String, InputState> {
    BTreeMap::from([("gt0001".to_owned(), InputState::Present)])
}

fn held(actions: &[A2bAction]) -> HeldGrant {
    HeldGrant {
        id: "grant-7".to_owned(),
        grant: grant_on(key("artefact-1", "opt-1"), actions),
    }
}

fn verdict(
    grant: Option<&HeldGrant>,
    deployment: Deployment,
    inputs: &BTreeMap<String, InputState>,
) -> A2bVerdict {
    let key = key("artefact-1", "opt-1");
    authorise(
        &A2bCheck {
            action: A2bAction::Score,
            key: &key,
            grant,
            deployment,
            inputs,
        },
        &mut record(),
    )
}

#[test]
fn an_a2b_action_with_every_condition_applies_and_names_its_grant() {
    let grant = held(&[A2bAction::Score]);
    let key = key("artefact-1", "opt-1");
    let mut record = record();
    let verdict = authorise(
        &A2bCheck {
            action: A2bAction::Score,
            key: &key,
            grant: Some(&grant),
            deployment: ON,
            inputs: &present(),
        },
        &mut record,
    );
    let A2bVerdict::Apply(authorised) = verdict else {
        panic!("expected the action to apply, got {verdict:?}");
    };
    assert_eq!(authorised.grant(), "grant-7");
    assert_eq!(authorised.action(), A2bAction::Score);
    assert_eq!(record.automation.class, AutomationClass::A2b);
    assert_eq!(record.automation.grant.as_deref(), Some("grant-7"));
}

#[test]
fn without_a_grant_the_a2b_action_is_a_proposal() {
    assert_eq!(
        verdict(None, ON, &present()),
        A2bVerdict::Propose {
            unmet: vec![Unmet::Grant]
        }
    );
}

#[test]
fn with_the_switch_off_the_a2b_action_is_a_proposal() {
    let grant = held(&[A2bAction::Score]);
    let off = Deployment {
        unattended_clinical: false,
        ..ON
    };
    assert_eq!(
        verdict(Some(&grant), off, &present()),
        A2bVerdict::Propose {
            unmet: vec![Unmet::Switch]
        }
    );
}

#[test]
fn a_switch_off_committed_on_another_replica_stops_the_next_a2b_action() {
    let grant = held(&[A2bAction::Score]);
    assert!(matches!(
        verdict(Some(&grant), ON, &present()),
        A2bVerdict::Apply(_)
    ));
    let read_in_the_next_transaction = Deployment {
        unattended_clinical: false,
        ..ON
    };
    assert!(matches!(
        verdict(Some(&grant), read_in_the_next_transaction, &present()),
        A2bVerdict::Propose { .. }
    ));
}

#[test]
fn without_the_cdr_declaration_the_a2b_action_is_a_proposal() {
    let grant = held(&[A2bAction::Score]);
    let undeclared = Deployment {
        cdr_binds_system_caller: false,
        ..ON
    };
    assert_eq!(
        verdict(Some(&grant), undeclared, &present()),
        A2bVerdict::Propose {
            unmet: vec![Unmet::CdrDeclaration]
        }
    );
}

#[test]
fn a_grant_on_another_action_or_a_changed_hash_does_not_cover_it() {
    let other_action = held(&[A2bAction::WorklistPriority]);
    assert_eq!(
        verdict(Some(&other_action), ON, &present()),
        A2bVerdict::Propose {
            unmet: vec![Unmet::Grant]
        }
    );
    let changed = HeldGrant {
        id: "grant-7".to_owned(),
        grant: grant_on(key("artefact-0", "opt-1"), &[A2bAction::Score]),
    };
    assert_eq!(
        verdict(Some(&changed), ON, &present()),
        A2bVerdict::Propose {
            unmet: vec![Unmet::Grant]
        }
    );
}

#[test]
fn an_absent_or_unknown_bound_input_withholds_the_action_and_is_recorded() {
    let grant = held(&[A2bAction::Score]);
    for state in [InputState::Absent, InputState::Unknown] {
        let inputs = BTreeMap::from([
            ("gt0001".to_owned(), InputState::Present),
            ("gt0003".to_owned(), state),
        ]);
        let key = key("artefact-1", "opt-1");
        let mut record = record();
        let verdict = authorise(
            &A2bCheck {
                action: A2bAction::WorklistPriority,
                key: &key,
                grant: Some(&grant),
                deployment: ON,
                inputs: &inputs,
            },
            &mut record,
        );
        assert_eq!(
            verdict,
            A2bVerdict::Withhold {
                bindings: vec!["gt0003".to_owned()]
            },
            "{state:?}"
        );
        assert_eq!(record.withheld_by, ["gt0003"]);
        assert_eq!(record.automation.class, AutomationClass::A2a);
        assert_eq!(record.automation.grant, None);
    }
}

fn read(
    grant: Option<&ferrotask_engine::automation::approval::Grant>,
    live: bool,
    deployment: Deployment,
) -> bool {
    let key = key("artefact-1", "opt-1");
    priority_applies(&PriorityRead {
        key: &key,
        grant,
        artefact_live: live,
        deployment,
    })
}

#[test]
fn a_stored_priority_orders_a_list_only_while_all_five_conditions_hold() {
    let grant = grant_on(key("artefact-1", "opt-1"), &[A2bAction::WorklistPriority]);
    let score_only = grant_on(key("artefact-1", "opt-1"), &[A2bAction::Score]);
    assert!(read(Some(&grant), true, ON));
    assert!(!read(None, true, ON), "no grant");
    assert!(!read(Some(&score_only), true, ON), "a grant not naming it");
    assert!(
        !read(Some(&grant), false, ON),
        "a halted or retired artefact"
    );
    assert!(
        !read(
            Some(&grant),
            true,
            Deployment {
                unattended_clinical: false,
                ..ON
            }
        ),
        "the switch off"
    );
    assert!(
        !read(
            Some(&grant),
            true,
            Deployment {
                cdr_binds_system_caller: false,
                ..ON
            }
        ),
        "no CDR declaration"
    );
}

#[test]
fn a_notification_or_enable_on_patient_data_is_posted_as_a_proposal_at_run_time() {
    assert_eq!(
        move_handling(Move::Enable {
            trigger: Trigger::PatientData
        }),
        Handling::Proposal
    );
}

#[test]
fn an_unattended_direct_cancellation_is_refused() {
    assert_eq!(
        cancellation(Cancellation::Direct {
            firing: Firing::NonHuman
        }),
        CancelVerdict::Refuse(Never::UnattendedCancel)
    );
    assert_eq!(
        cancellation(Cancellation::Direct {
            firing: Firing::Human
        }),
        CancelVerdict::Cancel
    );
}

#[test]
fn a_branch_decision_on_patient_values_removes_no_task_unattended() {
    assert_eq!(
        cancellation(Cancellation::Decision {
            firing: Firing::NonHuman,
            trigger: Trigger::PatientData
        }),
        CancelVerdict::Propose
    );
    assert_eq!(
        cancellation(Cancellation::Decision {
            firing: Firing::NonHuman,
            trigger: Trigger::Workflow
        }),
        CancelVerdict::Cancel
    );
    assert_eq!(
        cancellation(Cancellation::Decision {
            firing: Firing::Human,
            trigger: Trigger::PatientData
        }),
        CancelVerdict::Cancel
    );
}

fn resume(firing: Firing, steered_by: Trigger, confirmed: bool, commenced: bool) -> CancelVerdict {
    cancellation(Cancellation::Resume {
        firing,
        steered_by,
        confirmed,
        commenced,
    })
}

#[test]
fn a_resume_patient_data_can_steer_cancels_only_once_confirmed() {
    for firing in [Firing::Human, Firing::NonHuman] {
        assert_eq!(
            resume(firing, Trigger::PatientData, false, false),
            CancelVerdict::Propose
        );
    }
    assert_eq!(
        resume(Firing::Human, Trigger::PatientData, true, true),
        CancelVerdict::Cancel
    );
}

#[test]
fn a_workflow_resume_cancels_a_commenced_task_only_on_a_human_action() {
    assert_eq!(
        resume(Firing::NonHuman, Trigger::Workflow, false, false),
        CancelVerdict::Cancel
    );
    assert_eq!(
        resume(Firing::NonHuman, Trigger::Workflow, false, true),
        CancelVerdict::Hold
    );
    assert_eq!(
        resume(Firing::Human, Trigger::Workflow, false, true),
        CancelVerdict::Cancel
    );
}
