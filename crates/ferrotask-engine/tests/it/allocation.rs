// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Allocation of the PROC 2.0.0 draft ("Worklist operations", rule W2):
//! each of `claim`, `release`, `assign` and `reassign` with its
//! `ALLOCATION_EVENT`, and a case per refusal.

use ferrotask_engine::allocation::{
    Allocation, Caller, Match, Operation, Refusal, Rights, Target, allocate, matches,
};
use ferrotask_engine::history::Pending;
use ferrotask_engine::lifecycle::{self, Commits, Item, STATES, Task, WorkedBy};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::allocation_event::AllocationEvent;
use openehr_proc::draft::proc_2_0::history::allocation_kind::AllocationKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;

use crate::fixture::blank_task;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;

const PERSON: Item = Item::Task(Task {
    worked_by: WorkedBy::Person,
    commits: Commits::ToEhr,
});

const SYSTEM: Item = Item::Task(Task {
    worked_by: WorkedBy::System,
    commits: Commits::NotToEhr,
});

const NO_RIGHTS: Rights = Rights {
    assign: false,
    reassign: false,
};

const COORDINATOR: Rights = Rights {
    assign: true,
    reassign: true,
};

fn party(id: &str) -> PartyProxy {
    PartyProxy::PartyIdentified(
        PartyIdentifiedData {
            external_ref: None,
            name: Some(id.to_owned()),
            identifiers: None,
        }
        .into(),
    )
}

fn person(id: &str, rights: Rights) -> Caller {
    Caller::Person {
        party: party(id),
        rights,
    }
}

fn target<'a>(state: &'a TaskState, owner: Option<&'a PartyProxy>) -> Target<'a> {
    Target {
        item: PERSON,
        state,
        owner,
    }
}

fn assign(id: &str) -> Operation {
    Operation::Assign {
        party: party(id),
        matches: Match::Matches,
        roles: Vec::new(),
    }
}

fn reassign(id: &str) -> Operation {
    Operation::Reassign {
        party: party(id),
        matches: Match::Matches,
        roles: Vec::new(),
    }
}

fn terminal() -> impl Iterator<Item = &'static TaskState> {
    STATES
        .iter()
        .filter(|state| lifecycle::outcome(state).unwrap().is_terminal())
}

/// The `ALLOCATION_EVENT` an allocation records on a task execution whose
/// owner is the allocation's previous one, numbered 7.
fn event_of(allocation: &Allocation) -> AllocationEvent {
    let task = TaskExecution {
        uid: HierObjectId::new("8f1b6e0a-4c1d-4e8a-9a51-1d2c3b4a5f60").unwrap(),
        owner: allocation.previous().cloned().map(Box::new),
        state: TaskState::Underway,
        ..blank_task()
    };
    let time = Iso8601DateTime {
        value: "2026-12-11T09:00:00Z".to_owned(),
    };
    let (_, mut events) = allocation.record(&task, &time).unwrap();
    let ExecutionEvent::AllocationEvent(event) = events.remove(0).at(7) else {
        panic!("an allocation is an ALLOCATION_EVENT");
    };
    *event
}

/// The owner an allocation event sets; `None` when it sets none.
fn set_owner(event: &AllocationEvent) -> Option<Box<PartyProxy>> {
    event
        .change
        .as_deref()
        .and_then(|change| change.get("owner"))
        .map(|owner| Box::new(serde_json::from_value(owner.clone()).unwrap()))
}

#[test]
fn claim_makes_the_caller_owner_and_records_claimed() {
    let caller = person("nurse-a", NO_RIGHTS);
    let made = allocate(
        &caller,
        target(&TaskState::Available, None),
        Operation::Claim(Match::Matches),
    )
    .unwrap();
    assert_eq!(&AllocationKind::Claimed, made.kind());
    assert_eq!(Some(&party("nurse-a")), made.owner());
    assert_eq!(None, made.previous());
    assert_eq!(None, made.moved(), "a claim moves no state");
    let event = event_of(&made);
    let json = serde_json::to_string(&event).unwrap();
    assert!(json.contains(r#""_type":"ALLOCATION_EVENT""#), "{json}");
    assert!(json.contains(r#""kind":"claimed""#), "{json}");
    assert_eq!(AllocationKind::Claimed, event.kind);
    assert_eq!(EventSource::Performer, event.source);
    assert_eq!(event.actor, set_owner(&event));
    assert_eq!(7, event.sequence);
}

#[test]
fn a_system_claims_under_its_own_identity_as_a_service() {
    let caller = Caller::Service {
        party: party("integration"),
        rights: NO_RIGHTS,
    };
    let made = allocate(
        &caller,
        target(&TaskState::Available, None),
        Operation::Claim(Match::Matches),
    )
    .unwrap();
    let event = event_of(&made);
    assert_eq!(EventSource::Service, event.source);
    assert_eq!(Some(&party("integration")), made.owner());
}

#[test]
fn claim_is_refused_for_every_state_but_available() {
    for state in STATES.iter().filter(|s| **s != TaskState::Available) {
        assert_eq!(
            Err(Refusal::NotAvailable(state.clone())),
            allocate(
                &person("nurse-a", COORDINATOR),
                target(state, None),
                Operation::Claim(Match::Matches),
            ),
        );
    }
}

#[test]
fn claim_is_refused_for_a_task_with_an_owner() {
    let owner = party("nurse-b");
    assert_eq!(
        Err(Refusal::Owned),
        allocate(
            &person("nurse-a", COORDINATOR),
            target(&TaskState::Available, Some(&owner)),
            Operation::Claim(Match::Matches),
        ),
    );
}

#[test]
fn claim_is_refused_for_a_caller_outside_the_performer_spec() {
    assert_eq!(
        Err(Refusal::NoMatch),
        allocate(
            &person("porter", NO_RIGHTS),
            target(&TaskState::Available, None),
            Operation::Claim(Match::DoesNotMatch),
        ),
    );
}

#[test]
fn release_of_an_available_task_clears_the_owner_and_keeps_the_state() {
    let owner = party("nurse-a");
    let made = allocate(
        &person("nurse-a", NO_RIGHTS),
        target(&TaskState::Available, Some(&owner)),
        Operation::Release,
    )
    .unwrap();
    assert_eq!(&AllocationKind::Released, made.kind());
    assert_eq!(None, made.owner());
    assert_eq!(Some(&owner), made.previous());
    assert_eq!(None, made.moved());
    let event = event_of(&made);
    assert_eq!(AllocationKind::Released, event.kind);
    assert_eq!(None, set_owner(&event), "no owner once released");
    assert_eq!(Some(vec!["owner".to_owned()]), event.cleared);
}

#[test]
fn release_of_an_underway_or_suspended_task_returns_it_to_the_worklist() {
    let owner = party("nurse-a");
    for state in [TaskState::Underway, TaskState::Suspended] {
        let made = allocate(
            &person("nurse-a", NO_RIGHTS),
            target(&state, Some(&owner)),
            Operation::Release,
        )
        .unwrap();
        assert_eq!(Some(&TaskState::Available), made.moved(), "{state:?}");
        assert_eq!(None, made.owner());
        assert_eq!(&AllocationKind::Released, made.kind());
    }
    // A started task nobody claimed is released by a caller with the right
    // to reassign.
    let made = allocate(
        &person("coordinator", COORDINATOR),
        target(&TaskState::Underway, None),
        Operation::Release,
    )
    .unwrap();
    assert_eq!(Some(&TaskState::Available), made.moved());
}

#[test]
fn release_by_a_caller_with_the_right_to_reassign_needs_no_ownership() {
    let owner = party("nurse-a");
    let entitled = Rights {
        assign: false,
        reassign: true,
    };
    let made = allocate(
        &person("coordinator", entitled),
        target(&TaskState::Available, Some(&owner)),
        Operation::Release,
    )
    .unwrap();
    assert_eq!(None, made.owner());
    assert_eq!(
        Some(party("coordinator")),
        event_of(&made).actor.map(|a| *a)
    );
}

#[test]
fn release_is_refused_for_a_caller_neither_owner_nor_entitled() {
    let owner = party("nurse-a");
    let assigner = Rights {
        assign: true,
        reassign: false,
    };
    for state in [
        TaskState::Available,
        TaskState::Underway,
        TaskState::Suspended,
    ] {
        assert_eq!(
            Err(Refusal::NotEntitled(AllocationKind::Released)),
            allocate(
                &person("nurse-b", assigner),
                target(&state, Some(&owner)),
                Operation::Release,
            ),
        );
    }
}

#[test]
fn release_is_refused_outside_available_underway_and_suspended() {
    for state in STATES.iter().filter(|s| {
        !matches!(
            s,
            TaskState::Available | TaskState::Underway | TaskState::Suspended
        )
    }) {
        assert_eq!(
            Err(Refusal::NotReleasable(state.clone())),
            allocate(
                &person("coordinator", COORDINATOR),
                target(state, None),
                Operation::Release,
            ),
        );
    }
}

#[test]
fn release_is_refused_for_a_started_task_of_a_system() {
    for state in [TaskState::Underway, TaskState::Suspended] {
        assert_eq!(
            Err(Refusal::EngineCommenced),
            allocate(
                &person("coordinator", COORDINATOR),
                Target {
                    item: SYSTEM,
                    state: &state,
                    owner: None,
                },
                Operation::Release,
            ),
        );
    }
}

#[test]
fn release_is_refused_for_an_available_task_with_no_owner() {
    assert_eq!(
        Err(Refusal::Unowned),
        allocate(
            &person("coordinator", COORDINATOR),
            target(&TaskState::Available, None),
            Operation::Release,
        ),
    );
}

#[test]
fn assign_sets_the_owner_of_every_open_task() {
    for state in STATES
        .iter()
        .filter(|s| !lifecycle::outcome(s).unwrap().is_terminal())
    {
        let made = allocate(
            &person("coordinator", COORDINATOR),
            target(state, None),
            assign("nurse-a"),
        )
        .unwrap();
        assert_eq!(&AllocationKind::Assigned, made.kind());
        assert_eq!(Some(&party("nurse-a")), made.owner());
        assert_eq!(None, made.moved(), "{state:?}");
        let event = event_of(&made);
        assert_eq!(AllocationKind::Assigned, event.kind);
        assert_eq!(EventSource::Performer, event.source);
        assert_ne!(event.actor, set_owner(&event));
    }
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn an_assignment_records_the_roles_its_owner_was_matched_by() {
    let role: openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText =
        serde_json::from_value(serde_json::json!({
            "_type": "DV_CODED_TEXT", "value": "Ward nurse",
            "defining_code": {"_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
                "code_string": "at10"}
        }))
        .unwrap();
    let spec: openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec =
        serde_json::from_value(serde_json::json!({"_type": "PERFORMER_SPEC", "roles": [role]}))
            .unwrap();
    assert_eq!(Match::DoesNotMatch, matches(Some(&spec), &[]));
    assert_eq!(
        Match::Matches,
        matches(Some(&spec), std::slice::from_ref(&role))
    );
    let made = allocate(
        &person("coordinator", COORDINATOR),
        target(&TaskState::Available, None),
        Operation::Assign {
            party: party("nurse-a"),
            matches: matches(Some(&spec), std::slice::from_ref(&role)),
            roles: vec![role.clone()],
        },
    )
    .unwrap();
    assert_eq!(Some(vec![role]), event_of(&made).owner_roles);
}

#[test]
fn the_engine_assigns_by_a_deployment_rule_with_source_system_and_no_actor() {
    let made = allocate(
        &Caller::Engine,
        target(&TaskState::Available, None),
        assign("nurse-a"),
    )
    .unwrap();
    let event = event_of(&made);
    assert_eq!(EventSource::System, event.source);
    assert_eq!(None, event.actor, "Inv_no_actor_for_engine");
    assert_eq!(Some(&party("nurse-a")), made.owner());
}

#[test]
fn the_engine_never_claims_releases_or_reassigns() {
    let owner = party("nurse-a");
    for operation in [
        Operation::Claim(Match::Matches),
        Operation::Release,
        reassign("nurse-b"),
    ] {
        assert_eq!(
            Err(Refusal::EngineAllocates),
            allocate(
                &Caller::Engine,
                target(&TaskState::Available, Some(&owner)),
                operation,
            ),
        );
    }
}

#[test]
fn assign_and_reassign_are_refused_for_a_terminal_task() {
    let owner = party("nurse-a");
    for state in terminal() {
        assert_eq!(
            Err(Refusal::Terminal(state.clone())),
            allocate(
                &person("coordinator", COORDINATOR),
                target(state, None),
                assign("nurse-a"),
            ),
        );
        assert_eq!(
            Err(Refusal::Terminal(state.clone())),
            allocate(
                &person("coordinator", COORDINATOR),
                target(state, Some(&owner)),
                reassign("nurse-b"),
            ),
        );
    }
}

#[test]
fn assign_and_reassign_are_refused_without_the_right_to_assign() {
    let owner = party("nurse-a");
    let releaser = Rights {
        assign: false,
        reassign: true,
    };
    assert_eq!(
        Err(Refusal::NotEntitled(AllocationKind::Assigned)),
        allocate(
            &person("nurse-b", releaser),
            target(&TaskState::Available, None),
            assign("nurse-b"),
        ),
    );
    assert_eq!(
        Err(Refusal::NotEntitled(AllocationKind::Reassigned)),
        allocate(
            &person("nurse-b", releaser),
            target(&TaskState::Available, Some(&owner)),
            reassign("nurse-b"),
        ),
    );
}

#[test]
fn assign_and_reassign_are_refused_for_a_party_outside_the_performer_spec() {
    let owner = party("nurse-a");
    assert_eq!(
        Err(Refusal::NoMatch),
        allocate(
            &person("coordinator", COORDINATOR),
            target(&TaskState::Available, None),
            Operation::Assign {
                party: party("porter"),
                matches: Match::DoesNotMatch,
                roles: Vec::new(),
            },
        ),
    );
    assert_eq!(
        Err(Refusal::NoMatch),
        allocate(
            &person("coordinator", COORDINATOR),
            target(&TaskState::Available, Some(&owner)),
            Operation::Reassign {
                party: party("porter"),
                matches: Match::DoesNotMatch,
                roles: Vec::new(),
            },
        ),
    );
}

#[test]
fn assign_is_refused_for_a_task_with_an_owner() {
    let owner = party("nurse-a");
    assert_eq!(
        Err(Refusal::Owned),
        allocate(
            &person("coordinator", COORDINATOR),
            target(&TaskState::Available, Some(&owner)),
            assign("nurse-b"),
        ),
    );
}

#[test]
fn reassign_moves_the_owner_and_keeps_the_previous_one() {
    let owner = party("nurse-a");
    for state in [
        TaskState::Available,
        TaskState::Underway,
        TaskState::Suspended,
    ] {
        let made = allocate(
            &person("coordinator", COORDINATOR),
            target(&state, Some(&owner)),
            reassign("nurse-b"),
        )
        .unwrap();
        assert_eq!(&AllocationKind::Reassigned, made.kind());
        assert_eq!(Some(&party("nurse-b")), made.owner());
        assert_eq!(Some(&owner), made.previous());
        assert_eq!(None, made.moved(), "a reassignment keeps {state:?}");
        assert_eq!(AllocationKind::Reassigned, event_of(&made).kind);
    }
}

#[test]
fn reassign_is_refused_for_a_task_with_no_owner() {
    assert_eq!(
        Err(Refusal::Unowned),
        allocate(
            &person("coordinator", COORDINATOR),
            target(&TaskState::Available, None),
            reassign("nurse-b"),
        ),
    );
}

#[test]
fn reassign_is_refused_to_the_task_s_own_owner() {
    let owner = party("nurse-a");
    assert_eq!(
        Err(Refusal::SameOwner),
        allocate(
            &person("coordinator", COORDINATOR),
            target(&TaskState::Available, Some(&owner)),
            reassign("nurse-a"),
        ),
    );
}

#[test]
fn only_a_task_execution_in_a_task_state_is_allocated() {
    assert_eq!(
        Err(Refusal::NotATask),
        allocate(
            &person("coordinator", COORDINATOR),
            Target {
                item: Item::Group,
                state: &TaskState::Available,
                owner: None,
            },
            assign("nurse-a"),
        ),
    );
    assert_eq!(
        Err(Refusal::NotAState("claimed".to_owned())),
        allocate(
            &person("coordinator", COORDINATOR),
            target(&TaskState::Other("claimed".to_owned()), None),
            assign("nurse-a"),
        ),
    );
}

#[test]
fn every_allocation_changes_only_the_owner_and_the_release_state() {
    // Rule W2: each operation, from each state it admits, changes the owner;
    // only release of a started task also names a state, the table's row.
    let owner = party("nurse-a");
    for state in &STATES {
        for (owned, operation) in [
            (None, Operation::Claim(Match::Matches)),
            (Some(&owner), Operation::Release),
            (None, assign("nurse-b")),
            (Some(&owner), reassign("nurse-b")),
        ] {
            let release = operation == Operation::Release;
            let Ok(made) = allocate(
                &person("nurse-a", COORDINATOR),
                target(state, owned),
                operation,
            ) else {
                continue;
            };
            assert_ne!(owned, made.owner(), "the owner changes from {state:?}");
            let started = matches!(state, TaskState::Underway | TaskState::Suspended);
            if release && started {
                let row = lifecycle::TABLE
                    .iter()
                    .find(|row| row.from() == state && *row.verb() == TaskTransition::Release)
                    .unwrap();
                assert_eq!(Some(row.to()), made.moved());
            } else {
                assert_eq!(None, made.moved(), "{state:?}");
            }
            assert_eq!(None, event_of(&made).reason);
        }
    }
}

#[test]
fn the_event_names_its_task_execution_and_source() {
    let made = allocate(
        &person("nurse-a", NO_RIGHTS),
        target(&TaskState::Available, None),
        Operation::Claim(Match::Matches),
    )
    .unwrap();
    let event = event_of(&made);
    assert_eq!(
        Some("8f1b6e0a-4c1d-4e8a-9a51-1d2c3b4a5f60"),
        event.target.as_ref().map(HierObjectId::value)
    );
    assert_eq!("2026-12-11T09:00:00Z", event.time.value);
    assert_eq!(EventSource::Performer, event.source);
}

#[test]
fn the_event_sets_the_new_owner_or_clears_the_old_as_its_kind_requires() {
    let coordinator = person("coordinator", COORDINATOR);
    let reassigned = allocate(
        &coordinator,
        target(&TaskState::Available, Some(&party("nurse-a"))),
        reassign("nurse-b"),
    )
    .unwrap();
    let event = event_of(&reassigned);
    assert_eq!(Some(Box::new(party("nurse-b"))), set_owner(&event));
    assert_eq!(None, event.cleared, "a reassignment replaces the owner");
    let released = allocate(
        &person("nurse-a", NO_RIGHTS),
        target(&TaskState::Available, Some(&party("nurse-a"))),
        Operation::Release,
    )
    .unwrap();
    assert_eq!(
        Some(vec!["owner".to_owned()]),
        event_of(&released).cleared,
        "a release clears the owner (Inv_owner_by_kind)"
    );
    let claimed = allocate(
        &person("nurse-c", NO_RIGHTS),
        target(&TaskState::Available, None),
        Operation::Claim(Match::Matches),
    )
    .unwrap();
    assert_eq!(
        Some(Box::new(party("nurse-c"))),
        set_owner(&event_of(&claimed))
    );
    for made in [reassigned, released, claimed] {
        Pending::new(event_of(&made)).unwrap();
    }
}

#[test]
fn a_lapse_clears_the_owner_of_an_available_task_as_the_engine() {
    let owner = party("nurse-a");
    let made = allocate(
        &Caller::Engine,
        target(&TaskState::Available, Some(&owner)),
        Operation::Lapse,
    )
    .unwrap();
    assert_eq!(&AllocationKind::Released, made.kind());
    assert_eq!(None, made.owner());
    assert_eq!(Some(&owner), made.previous());
    assert_eq!(None, made.moved(), "a lapse moves no state");
    let event = event_of(&made);
    assert_eq!(EventSource::System, event.source);
    assert_eq!(None, event.actor, "Inv_no_actor_for_engine");
}

#[test]
fn a_lapse_never_moves_a_started_task() {
    let owner = party("nurse-a");
    for state in [TaskState::Underway, TaskState::Suspended] {
        assert_eq!(
            Err(Refusal::NotReleasable(state.clone())),
            allocate(
                &Caller::Engine,
                target(&state, Some(&owner)),
                Operation::Lapse,
            ),
        );
    }
}

#[test]
fn a_lapse_of_an_unowned_task_is_refused() {
    assert_eq!(
        Err(Refusal::Unowned),
        allocate(
            &Caller::Engine,
            target(&TaskState::Available, None),
            Operation::Lapse,
        ),
    );
}

#[test]
fn only_the_engine_lapses_a_claim() {
    let owner = party("nurse-a");
    assert_eq!(
        Err(Refusal::LapseByEngine),
        allocate(
            &person("coordinator", COORDINATOR),
            target(&TaskState::Available, Some(&owner)),
            Operation::Lapse,
        ),
    );
}
