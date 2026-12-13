// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `bulk_transition` and `bulk_assign` through the store's change set
//! (PROC 2.0.0 draft, "REST binding (ITS)", rule R4; "Worklist
//! operations", rule W3): each member is applied under its own row
//! version, all or none, a set holding a committing task or a stale member
//! changes nothing and names that member, and a set that is empty or names
//! a task twice is refused before anything is read. Each case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

use std::sync::atomic::{AtomicU64, Ordering};

use ferrotask_engine::allocation::{Caller, Match, Operation, Rights};
use ferrotask_engine::bulk::{BulkRefusal, Member};
use ferrotask_store::change_set::{
    self, Applied, Applying, Change, ChangeSetError, Header, MemberError,
};
use ferrotask_store::execution;
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_testkit::cdr::FixtureCdr;
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use uuid::Uuid;

use crate::executor::performing::committing;
use crate::executor::{EXECUTION, activate, at, create, group, nurse, task, work_plan};
use crate::support::{SERVICE, admitted, login_as, migrated};

/// The record each member keeps; its content is the route's to build.
const RECORD: &str = "{}";

/// The change sets applied so far, which numbers each set's uid.
static SETS: AtomicU64 = AtomicU64::new(1);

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

/// A store with [`EXECUTION`] activated: the coordination tasks `c1` and
/// `c2` and the committing task `w`, all reached at once.
async fn activated() -> (Store, SubjectKey, impl Sized) {
    let (postgres, owner) = migrated().await;
    let plan = work_plan(&group(
        "body",
        "parallel",
        &[task("c1"), task("c2"), committing("w")],
    ));
    crate::records::artefact(&owner, &plan).await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    (store, key, (postgres, owner))
}

/// A task: its item id, uid, row version, state and owner.
type Found = (String, Uuid, i64, String, Option<PartyProxy>);

/// Each task by item id.
async fn tasks(store: &Store, key: &SubjectKey) -> Vec<Found> {
    let mut conn = store.pool().acquire().await.unwrap();
    let mut found: Vec<_> = execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) => Some((
                task.item_id.clone(),
                execution::uuid(&task.uid).unwrap(),
                stored.row_version,
                task.state.as_str().to_owned(),
                task.owner.as_deref().cloned(),
            )),
            ItemExecution::GroupExecution(_) => None,
        })
        .collect();
    found.sort_by(|one, other| one.0.cmp(&other.0));
    found
}

/// The task `id` at the row version `found` read it.
fn target(found: &[Found], id: &str) -> Member<Uuid> {
    let (_, uid, row_version, _, _) = found.iter().find(|task| task.0 == id).unwrap();
    Member {
        task: *uid,
        preceding_version: *row_version,
    }
}

/// Applies `changes`, one member per target, as one change set by the
/// coordinator `allocator` at the database instant `now`.
async fn apply(
    store: &Store,
    key: &SubjectKey,
    targets: &[Member<Uuid>],
    change: Change<'_>,
    allocator: &Caller,
) -> Result<Vec<Applied>, ChangeSetError> {
    let (caller, at) = (nurse(), at());
    let now: ZonedDateTime = "2027-01-04T12:30:00+00:00[UTC]".parse().unwrap();
    let actor = party("coordinator-a");
    let members: Vec<Applying<'_>> = targets
        .iter()
        .map(|target| Applying {
            target: Some(*target),
            change,
            subject: Some(key),
            record: RECORD,
        })
        .collect();
    change_set::apply(
        store.pool(),
        &FixtureCdr::default(),
        Header {
            uid: Uuid::from_u128(
                0x0c5e_0000_0000_4000_8000_0000_0000_0000
                    | u128::from(SETS.fetch_add(1, Ordering::Relaxed)),
            ),
            actor: &actor,
            caller: &caller,
            allocator,
            at: &at,
            now: &now,
            data_category: "default",
            service: Some(SERVICE),
        },
        &members,
    )
    .await
}

const COMMENCE: Change<'static> = Change::Transition {
    verb: &TaskTransition::Commence,
    rights: ferrotask_engine::perform::Rights {
        reassign: false,
        correct_records: false,
    },
    reason: None,
    comment: None,
};

fn coordinator() -> Caller {
    Caller::Person {
        party: party("coordinator-a"),
        rights: Rights {
            assign: true,
            reassign: true,
        },
    }
}

async fn commence(
    store: &Store,
    key: &SubjectKey,
    targets: &[Member<Uuid>],
) -> Result<Vec<Applied>, ChangeSetError> {
    apply(store, key, targets, COMMENCE, &coordinator()).await
}

/// The states of the tasks, by item id.
fn states(found: &[Found]) -> Vec<(&str, &str)> {
    found
        .iter()
        .map(|task| (task.0.as_str(), task.3.as_str()))
        .collect()
}

/// The position of the member that failed, when its cause passes `is`.
fn failed_at(error: &ChangeSetError, is: impl Fn(&MemberError) -> bool) -> Option<usize> {
    match error {
        ChangeSetError::Member { index, cause } if is(cause) => Some(*index),
        _ => None,
    }
}

#[tokio::test]
async fn a_bulk_transition_moves_every_coordination_task_or_none() {
    if !admitted("a_bulk_transition_moves_every_coordination_task_or_none") {
        return;
    }
    let (store, key, _containers) = activated().await;
    let before = tasks(&store, &key).await;
    let refused = commence(&store, &key, &[target(&before, "c1"), target(&before, "w")])
        .await
        .unwrap_err();
    assert_eq!(
        Some(1),
        failed_at(&refused, |cause| matches!(
            cause,
            MemberError::Refused(BulkRefusal::NotCoordination)
        )),
        "{refused:?}"
    );
    let mut stale = target(&before, "c2");
    stale.preceding_version += 1;
    let refused = commence(&store, &key, &[target(&before, "c1"), stale])
        .await
        .unwrap_err();
    assert_eq!(
        Some(1),
        failed_at(&refused, |cause| matches!(
            cause,
            MemberError::Transition(ExecutorError::Conflict { .. })
        )),
        "{refused:?}"
    );
    assert_eq!(before, tasks(&store, &key).await, "nothing changed");

    let done = commence(
        &store,
        &key,
        &[target(&before, "c2"), target(&before, "c1")],
    )
    .await
    .unwrap();
    let after = tasks(&store, &key).await;
    assert_eq!(
        vec![("c1", "underway"), ("c2", "underway"), ("w", "available")],
        states(&after)
    );
    assert_eq!(
        vec![before[0].2 + 1, before[1].2 + 1],
        vec![after[0].2, after[1].2],
        "each member moved under its own row version"
    );
    let sequences: Vec<i64> = done
        .iter()
        .map(|applied| {
            assert_eq!(EXECUTION, applied.execution_id);
            let (uid, sequence) = applied.result.split_once("::").unwrap();
            assert_eq!(EXECUTION.to_string(), uid);
            sequence.parse().unwrap()
        })
        .collect();
    assert!(
        sequences.len() == 2 && sequences[0] < sequences[1],
        "each member names the event it appended, in list order: {sequences:?}"
    );
}

#[tokio::test]
async fn a_bulk_assign_assigns_and_reassigns_every_coordination_task_or_none() {
    if !admitted("a_bulk_assign_assigns_and_reassigns_every_coordination_task_or_none") {
        return;
    }
    let (store, key, _containers) = activated().await;
    let coordinator = coordinator();
    let (nurse_b, nurse_c) = (party("nurse-b"), party("nurse-c"));
    let to_b = |task: &TaskExecution, _: Option<&PerformerSpec>| assign(task, &nurse_b);
    let to_c = |task: &TaskExecution, _: Option<&PerformerSpec>| assign(task, &nurse_c);
    let before = tasks(&store, &key).await;
    let refused = apply(
        &store,
        &key,
        &[target(&before, "w"), target(&before, "c1")],
        Change::Allocation(&to_b),
        &coordinator,
    )
    .await
    .unwrap_err();
    assert_eq!(
        Some(0),
        failed_at(&refused, |cause| matches!(
            cause,
            MemberError::Refused(BulkRefusal::NotCoordination)
        )),
        "{refused:?}"
    );
    assert_eq!(before, tasks(&store, &key).await, "nothing changed");
    apply(
        &store,
        &key,
        &[target(&before, "c1"), target(&before, "c2")],
        Change::Allocation(&to_b),
        &coordinator,
    )
    .await
    .unwrap();
    let assigned = tasks(&store, &key).await;
    apply(
        &store,
        &key,
        &[target(&assigned, "c1"), target(&assigned, "c2")],
        Change::Allocation(&to_c),
        &coordinator,
    )
    .await
    .unwrap();
    let owners: Vec<(String, Option<PartyProxy>)> = tasks(&store, &key)
        .await
        .into_iter()
        .map(|task| (task.0, task.4))
        .collect();
    assert_eq!(
        vec![
            ("c1".to_owned(), Some(nurse_c.clone())),
            ("c2".to_owned(), Some(nurse_c.clone())),
            ("w".to_owned(), None)
        ],
        owners,
        "an owned task is reassigned"
    );
}

/// `assign` to `party`, or `reassign` when the task has an owner.
fn assign(task: &TaskExecution, party: &PartyProxy) -> Operation {
    let party = party.clone();
    if task.owner.is_some() {
        Operation::Reassign {
            party,
            matches: Match::Matches,
            roles: Vec::new(),
        }
    } else {
        Operation::Assign {
            party,
            matches: Match::Matches,
            roles: Vec::new(),
        }
    }
}

#[tokio::test]
async fn a_list_that_is_empty_or_names_a_task_twice_is_refused() {
    if !admitted("a_list_that_is_empty_or_names_a_task_twice_is_refused") {
        return;
    }
    let (store, key, _containers) = activated().await;
    assert!(matches!(
        commence(&store, &key, &[]).await,
        Err(ChangeSetError::List(BulkRefusal::Empty))
    ));
    let before = tasks(&store, &key).await;
    assert!(matches!(
        commence(
            &store,
            &key,
            &[target(&before, "c1"), target(&before, "c1")]
        )
        .await,
        Err(ChangeSetError::List(BulkRefusal::Twice(1)))
    ));
    assert_eq!(before, tasks(&store, &key).await);
}
