// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The commit point's re-check (`docs/architecture.md` section 10.3) and the
//! never-list items 1, 2, 4 and 5 at commit.

use std::collections::BTreeMap;

use ferrotask_engine::automation::class::{A2bAction, Never, RmClass};
use ferrotask_engine::automation::commit::{
    Change, Commit, CommitRefusal, Committer, Entry, Mode, check,
};
use ferrotask_engine::automation::run::{
    A2bCheck, A2bVerdict, Authorised, Deployment, HeldGrant, InputState, authorise,
};
use ferrotask_engine::automation::trigger::Trigger;
use openehr_cds::draft::cds_3_0::output::action_class::ActionClass;

use crate::automation::{ALL, NEVER_UNATTENDED, grant_on, key};

fn entry(rm: RmClass) -> Vec<Entry> {
    vec![Entry {
        output: "risk_score".to_owned(),
        rm_class: Some(rm),
    }]
}

fn approved(class: ActionClass) -> BTreeMap<String, ActionClass> {
    BTreeMap::from([("risk_score".to_owned(), class)])
}

fn logistics() -> Mode {
    Mode::Logistics {
        trigger: Trigger::Workflow,
    }
}

fn refusals(
    mode: Mode,
    committer: Committer,
    entries: &[Entry],
    approved: &BTreeMap<String, ActionClass>,
) -> Vec<CommitRefusal> {
    check(&Commit {
        mode,
        committer,
        change: Change::Create,
        entries,
        approved,
    })
    .err()
    .map(|refused| refused.refusals)
    .unwrap_or_default()
}

/// An authorisation for `action`, from a run-time check that passed.
fn authorised(action: A2bAction) -> Authorised {
    let key = key("artefact-1", "opt-1");
    let grant = HeldGrant {
        id: "grant-7".to_owned(),
        grant: grant_on(key.clone(), &[action]),
    };
    let inputs = BTreeMap::from([("notes".to_owned(), InputState::Present)]);
    match authorise(&A2bCheck {
        action,
        key: &key,
        grant: Some(&grant),
        deployment: Deployment {
            unattended_clinical: true,
            cdr_binds_system_caller: true,
        },
        inputs: &inputs,
    }) {
        A2bVerdict::Apply(authorised) => authorised,
        other => panic!("expected the action to apply, got {other:?}"),
    }
}

#[test]
fn an_unattended_logistics_admin_entry_commits() {
    assert_eq!(
        refusals(
            logistics(),
            Committer::Service,
            &entry(RmClass::AdminEntry),
            &approved(ActionClass::Logistics)
        ),
        Vec::<CommitRefusal>::new()
    );
}

#[test]
fn every_never_unattended_class_is_refused_for_an_unattended_commit() {
    for class in NEVER_UNATTENDED {
        let name = class.as_str().to_owned();
        let found = refusals(
            logistics(),
            Committer::Service,
            &entry(RmClass::AdminEntry),
            &approved(class),
        );
        assert_eq!(
            found,
            [CommitRefusal::Denied {
                output: "risk_score".to_owned(),
                class: name.clone()
            }],
            "{name}"
        );
        assert_eq!(found[0].never(), Some(Never::UnattendedOrder));
    }
}

#[test]
fn an_unattended_discharge_written_as_an_admin_entry_is_refused_at_commit() {
    assert_eq!(
        refusals(
            logistics(),
            Committer::Service,
            &entry(RmClass::AdminEntry),
            &approved(ActionClass::DischargeTransfer)
        ),
        [CommitRefusal::Denied {
            output: "risk_score".to_owned(),
            class: "discharge_transfer".to_owned()
        }]
    );
}

#[test]
fn an_unclassified_output_is_never_committed_unattended() {
    let found = refusals(
        logistics(),
        Committer::Service,
        &entry(RmClass::AdminEntry),
        &BTreeMap::new(),
    );
    assert_eq!(
        found,
        [CommitRefusal::Unclassified("risk_score".to_owned())]
    );
    assert_eq!(found[0].never(), Some(Never::UnattendedOrder));
}

#[test]
fn a_template_that_now_carries_an_instruction_is_refused_at_commit() {
    for rm in [RmClass::Instruction, RmClass::Action] {
        let found = refusals(
            logistics(),
            Committer::Service,
            &entry(rm),
            &approved(ActionClass::Logistics),
        );
        assert_eq!(
            found,
            [
                CommitRefusal::OrderOrCare {
                    output: "risk_score".to_owned(),
                    rm
                },
                CommitRefusal::NotPermitted {
                    output: "risk_score".to_owned(),
                    class: "logistics".to_owned()
                },
            ],
            "{rm:?}"
        );
    }
}

#[test]
fn a_logistics_commit_fired_by_patient_data_is_not_committed_unattended() {
    assert_eq!(
        refusals(
            Mode::Logistics {
                trigger: Trigger::PatientData
            },
            Committer::Service,
            &entry(RmClass::AdminEntry),
            &approved(ActionClass::Logistics)
        ),
        [CommitRefusal::NotPermitted {
            output: "risk_score".to_owned(),
            class: "logistics".to_owned()
        }]
    );
}

#[test]
fn an_authorised_score_commits_as_an_observation_or_evaluation_only() {
    for rm in [RmClass::Observation, RmClass::Evaluation] {
        assert_eq!(
            refusals(
                Mode::Score(authorised(A2bAction::Score)),
                Committer::Service,
                &entry(rm),
                &approved(ActionClass::Score)
            ),
            Vec::<CommitRefusal>::new(),
            "{rm:?}"
        );
    }
    assert_eq!(
        refusals(
            Mode::Score(authorised(A2bAction::Score)),
            Committer::Service,
            &entry(RmClass::AdminEntry),
            &approved(ActionClass::Score)
        ),
        [CommitRefusal::NotPermitted {
            output: "risk_score".to_owned(),
            class: "score".to_owned()
        }]
    );
}

#[test]
fn a_worklist_priority_authorisation_commits_nothing_to_the_cdr() {
    assert_eq!(
        refusals(
            Mode::Score(authorised(A2bAction::WorklistPriority)),
            Committer::Service,
            &entry(RmClass::Observation),
            &approved(ActionClass::Score)
        ),
        [CommitRefusal::NotPermitted {
            output: "risk_score".to_owned(),
            class: "score".to_owned()
        }]
    );
}

#[test]
fn every_class_but_logistics_and_score_is_refused_for_an_unattended_commit() {
    for class in ALL.into_iter().filter(|c| {
        !NEVER_UNATTENDED.contains(c) && !matches!(c, ActionClass::Logistics | ActionClass::Score)
    }) {
        for mode in [logistics(), Mode::Score(authorised(A2bAction::Score))] {
            assert!(
                !refusals(
                    mode,
                    Committer::Service,
                    &entry(RmClass::Observation),
                    &approved(class.clone())
                )
                .is_empty(),
                "{}",
                class.as_str()
            );
        }
    }
}

#[test]
fn a_clinician_commits_an_instruction_in_one_action_under_their_identity() {
    assert_eq!(
        refusals(
            Mode::Person {
                triggered_by: "practitioner-test-1".to_owned()
            },
            Committer::Person("practitioner-test-1".to_owned()),
            &entry(RmClass::Instruction),
            &approved(ActionClass::Order)
        ),
        Vec::<CommitRefusal>::new()
    );
}

#[test]
fn a_person_triggered_commit_under_another_identity_is_refused() {
    for committer in [
        Committer::Person("practitioner-test-2".to_owned()),
        Committer::Service,
        Committer::Shared,
    ] {
        let found = refusals(
            Mode::Person {
                triggered_by: "practitioner-test-1".to_owned(),
            },
            committer.clone(),
            &entry(RmClass::Observation),
            &approved(ActionClass::ObservationNote),
        );
        assert_eq!(found, [CommitRefusal::ForeignIdentity], "{committer:?}");
        assert_eq!(found[0].never(), Some(Never::ForeignIdentity));
    }
}

#[test]
fn an_unattended_commit_under_a_person_identity_is_refused() {
    assert_eq!(
        refusals(
            logistics(),
            Committer::Person("practitioner-test-1".to_owned()),
            &entry(RmClass::AdminEntry),
            &approved(ActionClass::Logistics)
        ),
        [CommitRefusal::ForeignIdentity]
    );
}

#[test]
fn a_change_to_a_human_authored_entry_is_refused() {
    for change in [
        Change::Amend {
            human_authored: true,
        },
        Change::Delete {
            human_authored: true,
        },
    ] {
        let entries = entry(RmClass::Observation);
        let approved = approved(ActionClass::Score);
        let refused = check(&Commit {
            mode: Mode::Score(authorised(A2bAction::Score)),
            committer: Committer::Service,
            change,
            entries: &entries,
            approved: &approved,
        })
        .unwrap_err();
        assert_eq!(refused.refusals, [CommitRefusal::HumanEntryChanged]);
        assert_eq!(refused.refusals[0].never(), Some(Never::HumanEntryChanged));
    }
}

#[test]
fn an_engine_authored_entry_may_be_amended() {
    let entries = entry(RmClass::Observation);
    let approved = approved(ActionClass::Score);
    assert!(
        check(&Commit {
            mode: Mode::Score(authorised(A2bAction::Score)),
            committer: Committer::Service,
            change: Change::Amend {
                human_authored: false
            },
            entries: &entries,
            approved: &approved,
        })
        .is_ok()
    );
}

#[test]
fn an_a2b_engine_commit_names_the_decision_record_the_artefact_the_grant_and_its_approver() {
    use ferrotask_engine::cdr::EngineAudit;

    let authorised = authorised(A2bAction::Score);
    assert_eq!("approver-test-1", authorised.approver());
    assert!(
        !format!("{authorised:?}").contains("approver-test-1"),
        "the approver never renders through Debug"
    );
    let a1 = EngineAudit::new("dr-1", "00ff");
    assert_eq!(
        "FerroTASK engine commit: decision record dr-1, artefact sha256 00ff",
        a1.description()
    );
    assert_eq!(
        "FerroTASK engine commit: decision record dr-1, artefact sha256 00ff, \
         A2b grant grant-7 approved by approver-test-1",
        a1.under(&authorised).description()
    );
}
