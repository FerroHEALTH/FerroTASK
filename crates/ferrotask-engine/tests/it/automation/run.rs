// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The run-time checks of `docs/architecture.md` section 10.3: an A2b action
//! with and without each of its conditions, the read-time priority check,
//! and cancellations by the PROC 2.0.0 draft's rules (section 10.4 items 6
//! and 7).

use std::collections::BTreeMap;

use ferrotask_engine::automation::class::{A2bAction, Never};
use ferrotask_engine::automation::run::{
    A2bCheck, A2bVerdict, CancelVerdict, Cancellation, Deployment, GrantStanding, HeldGrant,
    InputState, Revert, RevertCause, Standing, Unmet, authorise, cancellation, revert_cause,
    reverted,
};
use ferrotask_engine::automation::trigger::{Firing, Trigger};
use ferrotask_engine::worklist::Priority;

use crate::automation::{grant_on, key};

const ON: Deployment = Deployment {
    unattended_clinical: true,
    cdr_binds_system_caller: true,
};

fn present() -> BTreeMap<String, InputState> {
    BTreeMap::from([("notes".to_owned(), InputState::Present)])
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
    authorise(&A2bCheck {
        action: A2bAction::Score,
        key: &key,
        grant,
        deployment,
        inputs,
    })
}

#[test]
fn an_a2b_action_with_every_condition_applies_and_names_its_grant() {
    let grant = held(&[A2bAction::Score]);
    let key = key("artefact-1", "opt-1");
    let verdict = authorise(&A2bCheck {
        action: A2bAction::Score,
        key: &key,
        grant: Some(&grant),
        deployment: ON,
        inputs: &present(),
    });
    let A2bVerdict::Apply(authorised) = verdict else {
        panic!("expected the action to apply, got {verdict:?}");
    };
    assert_eq!(authorised.grant(), "grant-7");
    assert_eq!(authorised.action(), A2bAction::Score);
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
fn an_absent_or_unknown_input_withholds_the_action_and_names_it() {
    let grant = held(&[A2bAction::Score]);
    for state in [InputState::Absent, InputState::Unknown] {
        let inputs = BTreeMap::from([
            ("notes".to_owned(), InputState::Present),
            ("birth_date".to_owned(), state),
        ]);
        let key = key("artefact-1", "opt-1");
        let verdict = authorise(&A2bCheck {
            action: A2bAction::WorklistPriority,
            key: &key,
            grant: Some(&grant),
            deployment: ON,
            inputs: &inputs,
        });
        assert_eq!(
            verdict,
            A2bVerdict::Withhold {
                inputs: vec!["birth_date".to_owned()]
            },
            "{state:?}"
        );
    }
}

const STANDING: Standing = Standing {
    grant: GrantStanding::Held,
    halted: false,
    ceilings: true,
    deployment: ON,
};

#[test]
fn an_applied_priority_stands_only_while_every_condition_holds() {
    assert_eq!(None, revert_cause(STANDING));
    for (standing, cause) in [
        (
            Standing {
                grant: GrantStanding::Withdrawn,
                ..STANDING
            },
            RevertCause::Withdrawal,
        ),
        (
            Standing {
                grant: GrantStanding::Lapsed,
                ..STANDING
            },
            RevertCause::Lapse,
        ),
        (
            Standing {
                grant: GrantStanding::Retired,
                ..STANDING
            },
            RevertCause::Retirement,
        ),
        (
            Standing {
                halted: true,
                ..STANDING
            },
            RevertCause::Halt,
        ),
        (
            Standing {
                ceilings: false,
                ..STANDING
            },
            RevertCause::Ceiling,
        ),
        (
            Standing {
                deployment: Deployment {
                    unattended_clinical: false,
                    ..ON
                },
                ..STANDING
            },
            RevertCause::Switch,
        ),
        (
            Standing {
                deployment: Deployment {
                    cdr_binds_system_caller: false,
                    ..ON
                },
                ..STANDING
            },
            RevertCause::Declaration,
        ),
    ] {
        assert_eq!(Some(cause), revert_cause(standing), "{cause:?}");
    }
}

#[test]
fn the_grant_is_judged_before_the_halt_the_ceilings_the_switch_and_the_declaration() {
    let everything_ended = Standing {
        grant: GrantStanding::Retired,
        halted: true,
        ceilings: false,
        deployment: Deployment {
            unattended_clinical: false,
            cdr_binds_system_caller: false,
        },
    };
    assert_eq!(
        Some(RevertCause::Retirement),
        revert_cause(everything_ended)
    );
    assert_eq!(
        RevertCause::ALL.len(),
        RevertCause::ALL
            .iter()
            .map(|cause| cause.code())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        "every cause has its own code"
    );
}

#[test]
fn a_revert_sets_back_the_prior_priority_only_while_the_act_s_value_stands() {
    let urgent = Priority::Urgent.coded();
    let stat = Priority::Stat.coded();
    assert_eq!(
        Revert::SetBack(Some(Priority::Routine)),
        reverted(Some(&urgent), Priority::Urgent, Some(Priority::Routine))
    );
    assert_eq!(
        Revert::SetBack(None),
        reverted(Some(&urgent), Priority::Urgent, None),
        "a task with no priority before the act has none after its revert"
    );
    assert_eq!(
        Revert::Stays,
        reverted(Some(&stat), Priority::Urgent, Some(Priority::Routine)),
        "a performer's priority since the act stays"
    );
    assert_eq!(Revert::Stays, reverted(None, Priority::Urgent, None));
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

fn scope_exit(trigger: Trigger, confirmed: bool, started: bool) -> CancelVerdict {
    cancellation(Cancellation::ScopeExit {
        trigger,
        confirmed,
        started,
    })
}

// NOTE: PROC 2.0.0 draft, "Engine moves, confirmation and the never-list": an exit on patient data is a proposal.
#[test]
fn a_scope_exit_on_patient_data_cancels_only_once_confirmed() {
    assert_eq!(
        scope_exit(Trigger::PatientData, false, false),
        CancelVerdict::Propose
    );
    assert_eq!(
        scope_exit(Trigger::PatientData, true, false),
        CancelVerdict::Cancel
    );
}

// NOTE: PROC 2.0.0 draft, "Interruption of underway work": a person's started task is held, never cancelled.
#[test]
fn a_scope_exit_holds_a_persons_started_task_and_cancels_the_rest() {
    assert_eq!(
        scope_exit(Trigger::Workflow, false, false),
        CancelVerdict::Cancel
    );
    for (trigger, confirmed) in [(Trigger::Workflow, false), (Trigger::PatientData, true)] {
        assert_eq!(
            scope_exit(trigger, confirmed, true),
            CancelVerdict::Hold,
            "{trigger:?}"
        );
    }
}

// NOTE: docs/architecture.md section 10.3: a grant the store matched to the program is judged by the engine alone.
#[test]
fn a_stored_grant_authorises_only_the_actions_it_names_with_the_switch_and_the_declaration() {
    use ferrotask_engine::automation::class::RmClass;
    use ferrotask_engine::automation::commit::{self, Change, Commit, Committer, Entry, Mode};
    use ferrotask_engine::automation::run::{StoredGrant, authorise_stored};
    use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;

    let on = Deployment {
        unattended_clinical: true,
        cdr_binds_system_caller: true,
    };
    let actions = ["score".to_owned()];
    let grant = || {
        Some(StoredGrant {
            id: "7",
            actions: &actions,
            approver: "clinician-b",
        })
    };
    let A2bVerdict::Apply(authorised) = authorise_stored(A2bAction::Score, grant(), on, &present())
    else {
        panic!("every condition holds");
    };
    assert_eq!(
        ("7", "clinician-b"),
        (authorised.grant(), authorised.approver())
    );
    assert_eq!(
        A2bVerdict::Propose {
            unmet: vec![Unmet::Grant]
        },
        authorise_stored(A2bAction::WorklistPriority, grant(), on, &present()),
        "a grant names the action"
    );
    assert_eq!(
        A2bVerdict::Propose {
            unmet: vec![Unmet::Switch, Unmet::CdrDeclaration]
        },
        authorise_stored(
            A2bAction::Score,
            grant(),
            Deployment {
                unattended_clinical: false,
                cdr_binds_system_caller: false,
            },
            &present()
        )
    );
    let absent = BTreeMap::from([("inputs".to_owned(), InputState::Absent)]);
    assert!(matches!(
        authorise_stored(A2bAction::Score, grant(), on, &absent),
        A2bVerdict::Withhold { .. }
    ));
    let approved = BTreeMap::from([("score".to_owned(), ActionClass::Score)]);
    let check = |rm: RmClass| {
        commit::check(&Commit {
            mode: Mode::Score(authorised.clone()),
            committer: Committer::Service,
            change: Change::Create,
            entries: &[Entry {
                output: "score".to_owned(),
                rm_class: Some(rm),
            }],
            approved: &approved,
        })
    };
    assert!(
        check(RmClass::Evaluation).is_ok(),
        "a score as an EVALUATION"
    );
    assert!(check(RmClass::Instruction).is_err(), "never an INSTRUCTION");
}
