// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Allocation through the store (PROC 2.0.0 draft, "Worklist operations",
//! rule W2): each operation writes the owner, and the state only for the
//! release of a started task, with its `ALLOCATION_EVENT` and that
//! release's `TASK_TRANSITION_EVENT`, and two replicas racing to claim one
//! task give one owner.

use ferrotask_engine::allocation::{self, Caller, Match, Operation, Rights, Target};
use ferrotask_engine::history::{Attribution, Header, ItemExecution, Move};
use ferrotask_engine::lifecycle::{Cause, Commits, Item, Task, WorkedBy};
use ferrotask_store::history;
use ferrotask_store::store::Store;
use ferrotask_store::transition::{
    self, Applied, Build, Recording, Step, TaskKey, TransitionError,
};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_proc::draft::proc_2_0::history::allocation_kind::AllocationKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use uuid::Uuid;

use crate::history::waiting_on_the_row;
use crate::support::{admitted, login_as, migrated, reconnect, run};

const INSTANCE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00a1);

const TASK: TaskKey<'static> = TaskKey {
    instance_id: INSTANCE,
    task_path: "/t1",
};

const PERSON: Item = Item::Task(Task {
    worked_by: WorkedBy::Person,
    commits: Commits::ToEhr,
});

const COORDINATOR: Rights = Rights {
    assign: true,
    reassign: true,
};

/// An instance of a TP artefact with one task, `/t1`, in `state`.
async fn instance(owner: &Store, state: &str) {
    run(
        owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode(repeat('aa', 32), 'hex'), 'tp', 'plan', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO plan_instance (instance_id, artefact_hash, key_id, ehr_id_sealed, seal_algorithm, plan_state, materialised) \
             VALUES ('{INSTANCE}', decode(repeat('aa', 32), 'hex'), gen_random_uuid(), decode(repeat('cc', 40), 'hex'), 'aes-256-gcm', 'active', '{{}}'); \
             INSERT INTO task_state (instance_id, task_path, lifecycle_state) VALUES ('{INSTANCE}', '/t1', '{state}')"
        ),
    )
    .await
    .unwrap();
}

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

/// The task execution `/t1` is.
const EXECUTION: &str = "8f1b6e0a-4c1d-4e8a-9a51-1d2c3b4a5f60";

/// Applies `operation` by `caller` through the store at row version
/// `expected`, recording its event, and a release's move, in the history.
async fn allocate(
    store: &Store,
    caller: Caller,
    operation: Operation,
    expected: i64,
) -> Result<Applied, TransitionError<allocation::Refusal>> {
    let recording = Recording {
        data_category: "default",
        subject: None,
    };
    transition::apply(store.pool(), TASK, expected, recording, move |row| {
        let state = TaskState::from_wire(&row.lifecycle_state);
        let made = allocation::allocate(
            &caller,
            Target {
                item: PERSON,
                state: &state,
                owner: row.owner.as_ref(),
            },
            operation,
        )?;
        let time = Iso8601DateTime {
            value: "2026-12-11T09:00:00Z".to_owned(),
        };
        let allocated = made.clone();
        let mut events: Vec<Build> = vec![Box::new(move |sequence| {
            ExecutionEvent::from(allocated.event(
                HierObjectId::new(EXECUTION).unwrap(),
                sequence,
                time,
            ))
        })];
        if let Some(to) = made.moved() {
            let Caller::Person { party, .. } = &caller else {
                panic!("a person releases the task here");
            };
            let header = Header::new(
                &"2026-12-11T10:00:00+01:00[Europe/Amsterdam]"
                    .parse()
                    .unwrap(),
                Attribution::new(EventSource::Performer, Some(party.clone())).unwrap(),
            );
            let execution = ItemExecution {
                uid: HierObjectId::new(EXECUTION).unwrap(),
                item_id: "t1".to_owned(),
                execution_number: 1,
            };
            let step = Move {
                item: PERSON,
                from: &state,
                verb: &TaskTransition::Release,
                cause: &Cause::Performer,
            };
            let (moved, pending) =
                ferrotask_engine::history::transition(&execution, &step, header, Vec::new(), None)
                    .unwrap();
            assert_eq!(to, &moved);
            events.push(Box::new(move |sequence| pending.at(sequence)));
        }
        Ok(Step {
            lifecycle_state: made
                .moved()
                .map_or(row.lifecycle_state.clone(), |to| to.as_str().to_owned()),
            owner: made.owner().cloned(),
            events,
        })
    })
    .await
}

/// The task row: its state, its owner and its version.
async fn row(owner: &Store) -> (String, Option<PartyProxy>, i64) {
    let (state, party_json, version): (String, Option<String>, i64) = sqlx::query_as(
        "SELECT lifecycle_state, owner::text, row_version FROM task_state WHERE task_path = '/t1'",
    )
    .fetch_one(owner.pool())
    .await
    .unwrap();
    (
        state,
        party_json.map(|json| serde_json::from_str(&json).unwrap()),
        version,
    )
}

/// The kind and owner of the allocation event at row index `seq`, with
/// `rows` rows in the history.
async fn recorded_of(
    owner: &Store,
    seq: usize,
    rows: usize,
) -> (AllocationKind, Option<PartyProxy>) {
    let stored = history::rows(owner.pool(), INSTANCE).await.unwrap();
    assert_eq!(rows, stored.len(), "the history rows of the allocations");
    let row = &stored[seq];
    assert_eq!("ALLOCATION_EVENT", row.event_kind);
    let Some(ExecutionEvent::AllocationEvent(event)) =
        history::decode(&row.event_kind, &row.body).unwrap()
    else {
        panic!("an allocation event");
    };
    assert_eq!(row.seq, event.sequence);
    (event.kind, event.owner.map(|owner| *owner))
}

/// The kind and owner of the allocation event at row index `seq`, the
/// newest, one history row per allocation.
async fn recorded(owner: &Store, seq: usize) -> (AllocationKind, Option<PartyProxy>) {
    recorded_of(owner, seq, seq + 1).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_replicas_racing_to_claim_one_task_give_one_owner() {
    if !admitted("two_replicas_racing_to_claim_one_task_give_one_owner") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner, "available").await;
    let one = login_as(&postgres, &owner, "ferrotask_application").await;
    let two = reconnect(&postgres, "ferrotask_application").await;

    // A third session holds the task row, so each replica reads the unowned
    // task at version 0, decides its claim, and waits at its update.
    let mut holder = owner.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM task_state WHERE task_path = '/t1' FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let racer = |replica: Store, id: &'static str| {
        tokio::spawn(async move {
            allocate(
                &replica,
                person(id, Rights::default()),
                Operation::Claim(Match::Matches),
                0,
            )
            .await
        })
    };
    let first = racer(one, "nurse-a");
    let second = racer(two.clone(), "nurse-b");
    waiting_on_the_row(&owner, 2).await;
    holder.commit().await.unwrap();
    let outcomes = [first.await.unwrap(), second.await.unwrap()];
    assert_eq!(
        1,
        outcomes.iter().filter(|o| o.is_ok()).count(),
        "{outcomes:?}"
    );
    assert!(
        outcomes
            .iter()
            .any(|o| matches!(o, Err(TransitionError::Conflict { expected: 0 }))),
        "the other claim loses the version comparison: {outcomes:?}"
    );
    let winner = if outcomes[0].is_ok() {
        party("nurse-a")
    } else {
        party("nurse-b")
    };
    let (state, holder_party, version) = row(&owner).await;
    assert_eq!("available", state, "a claim moves no state");
    assert_eq!(Some(&winner), holder_party.as_ref());
    assert_eq!(1, version);
    assert_eq!(
        (AllocationKind::Claimed, Some(winner)),
        recorded(&owner, 0).await
    );
    history::verify(owner.pool(), INSTANCE).await.unwrap();

    // The loser, retrying on the row it now reads, is refused: the task has
    // an owner.
    let retry = allocate(
        &two,
        person("nurse-c", Rights::default()),
        Operation::Claim(Match::Matches),
        1,
    )
    .await;
    assert!(matches!(
        retry,
        Err(TransitionError::Refused(allocation::Refusal::Owned))
    ));
}

#[tokio::test]
async fn each_operation_changes_only_the_owner_and_records_its_event() {
    if !admitted("each_operation_changes_only_the_owner_and_records_its_event") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner, "available").await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let coordinator = || person("coordinator", COORDINATOR);

    allocate(&application, coordinator(), assign_to("nurse-a"), 0)
        .await
        .unwrap();
    assert_eq!(
        ("available".to_owned(), Some(party("nurse-a")), 1),
        row(&owner).await
    );
    assert_eq!(
        (AllocationKind::Assigned, Some(party("nurse-a"))),
        recorded(&owner, 0).await
    );

    allocate(&application, coordinator(), reassign_to("nurse-b"), 1)
        .await
        .unwrap();
    assert_eq!(
        ("available".to_owned(), Some(party("nurse-b")), 2),
        row(&owner).await
    );
    assert_eq!(
        (AllocationKind::Reassigned, Some(party("nurse-b"))),
        recorded(&owner, 1).await
    );

    allocate(
        &application,
        person("nurse-b", Rights::default()),
        Operation::Release,
        2,
    )
    .await
    .unwrap();
    assert_eq!(("available".to_owned(), None, 3), row(&owner).await);
    assert_eq!((AllocationKind::Released, None), recorded(&owner, 2).await);

    allocate(
        &application,
        person("nurse-c", Rights::default()),
        Operation::Claim(Match::Matches),
        3,
    )
    .await
    .unwrap();
    assert_eq!(
        ("available".to_owned(), Some(party("nurse-c")), 4),
        row(&owner).await
    );
    assert_eq!(
        (AllocationKind::Claimed, Some(party("nurse-c"))),
        recorded(&owner, 3).await
    );
    history::verify(owner.pool(), INSTANCE).await.unwrap();
}

#[tokio::test]
async fn release_of_an_underway_task_returns_it_to_the_worklist() {
    if !admitted("release_of_an_underway_task_returns_it_to_the_worklist") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner, "underway").await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    allocate(
        &application,
        person("coordinator", COORDINATOR),
        assign_to("nurse-a"),
        0,
    )
    .await
    .unwrap();
    allocate(
        &application,
        person("nurse-a", Rights::default()),
        Operation::Release,
        1,
    )
    .await
    .unwrap();
    assert_eq!(("available".to_owned(), None, 2), row(&owner).await);
    assert_eq!(
        (AllocationKind::Released, None),
        recorded_of(&owner, 1, 3).await
    );
    let rows = history::rows(owner.pool(), INSTANCE).await.unwrap();
    let Some(ExecutionEvent::TaskTransitionEvent(moved)) =
        history::decode(&rows[2].event_kind, &rows[2].body).unwrap()
    else {
        panic!("the release's move follows its allocation event");
    };
    let moved = serde_json::to_value(moved).unwrap();
    assert_eq!(
        ("release", "underway", "available", "performer"),
        (
            moved["transition"].as_str().unwrap(),
            moved["from_state"].as_str().unwrap(),
            moved["to_state"].as_str().unwrap(),
            moved["source"].as_str().unwrap()
        )
    );
}

#[tokio::test]
async fn a_refused_allocation_stores_nothing() {
    if !admitted("a_refused_allocation_stores_nothing") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner, "completed").await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let refused = allocate(
        &application,
        person("coordinator", COORDINATOR),
        assign_to("nurse-a"),
        0,
    )
    .await;
    assert!(matches!(
        refused,
        Err(TransitionError::Refused(allocation::Refusal::Terminal(
            TaskState::Completed
        )))
    ));
    assert_eq!(("completed".to_owned(), None, 0), row(&owner).await);
    assert_eq!(
        Vec::<history::Row>::new(),
        history::rows(owner.pool(), INSTANCE).await.unwrap()
    );
}

fn assign_to(id: &str) -> Operation {
    Operation::Assign {
        party: party(id),
        matches: Match::Matches,
    }
}

fn reassign_to(id: &str) -> Operation {
    Operation::Reassign {
        party: party(id),
        matches: Match::Matches,
    }
}
