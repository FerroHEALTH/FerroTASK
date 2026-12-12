// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `bulk_transition` and `bulk_assign` through the store (PROC 2.0.0
//! draft, "Worklist operations", rule W3): each member is applied under its
//! own row version, all or none, a list holding a committing task or a
//! stale member changes nothing and names that member, and a list that is
//! empty or names a task twice is refused before anything is read. Each
//! case says it skipped and returns at once without `FERROTASK_E2E=1`.

use ferrotask_engine::allocation::{Caller, Match, Rights};
use ferrotask_engine::bulk::{BulkRefusal, Member};
use ferrotask_engine::execution::Act;
use ferrotask_store::bulk::{
    self, BulkAssign, BulkError, BulkTransition, Item, MemberError, Recorded,
};
use ferrotask_store::execution;
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_testkit::cdr::FixtureCdr;
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use uuid::Uuid;

use crate::executor::{EXECUTION, activate, at, committing, create, group, nurse, task, work_plan};
use crate::support::{SERVICE, admitted, login_as, migrated};

const RECORDED: Recorded<'static> = Recorded {
    data_category: "default",
    service: Some(SERVICE),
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
    let key = SubjectKey::generate().unwrap();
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

fn item<'a>(found: &[Found], id: &str, key: &'a SubjectKey) -> Item<'a> {
    let (_, uid, row_version, _, _) = found.iter().find(|task| task.0 == id).unwrap();
    Item {
        member: Member {
            task: *uid,
            preceding_version: *row_version,
        },
        subject: Some(key),
    }
}

async fn commence(store: &Store, items: &[Item<'_>]) -> Result<Vec<bulk::Done>, BulkError> {
    let (caller, at) = (nurse(), at());
    bulk::bulk_transition(
        store.pool(),
        &FixtureCdr::default(),
        items,
        &BulkTransition {
            verb: &TaskTransition::Commence,
            rights: ferrotask_engine::perform::Rights::default(),
            comment: None,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        RECORDED,
    )
    .await
}

/// The states of the tasks, by item id.
fn states(found: &[Found]) -> Vec<(&str, &str)> {
    found
        .iter()
        .map(|task| (task.0.as_str(), task.3.as_str()))
        .collect()
}

/// The position of the member that failed, when its cause passes `is`.
fn failed_at(error: &BulkError, is: impl Fn(&MemberError) -> bool) -> Option<usize> {
    match error {
        BulkError::Member { index, cause, .. } if is(cause) => Some(*index),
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
    let refused = commence(
        &store,
        &[item(&before, "c1", &key), item(&before, "w", &key)],
    )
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
    let mut stale = item(&before, "c2", &key);
    stale.member.preceding_version += 1;
    let refused = commence(&store, &[item(&before, "c1", &key), stale])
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
        &[item(&before, "c2", &key), item(&before, "c1", &key)],
    )
    .await
    .unwrap();
    let after = tasks(&store, &key).await;
    assert_eq!(
        vec![("c1", "underway"), ("c2", "underway"), ("w", "available")],
        states(&after)
    );
    assert_eq!(
        vec![(after[1].1, after[1].2), (after[0].1, after[0].2)],
        done.iter()
            .map(|done| (done.task, done.row_version))
            .collect::<Vec<_>>(),
        "each member reports its new row version, in list order"
    );
}

#[tokio::test]
async fn a_bulk_assign_assigns_and_reassigns_every_coordination_task_or_none() {
    if !admitted("a_bulk_assign_assigns_and_reassigns_every_coordination_task_or_none") {
        return;
    }
    let (store, key, _containers) = activated().await;
    let coordinator = Caller::Person {
        party: party("coordinator-a"),
        rights: Rights {
            assign: true,
            reassign: true,
        },
    };
    let now: ZonedDateTime = "2027-01-04T12:30:00+00:00[UTC]".parse().unwrap();
    let matches = |_: Option<&_>| Match::Matches;
    let (nurse_b, nurse_c) = (party("nurse-b"), party("nurse-c"));
    let assign = |to| BulkAssign {
        party: to,
        matches: &matches,
        caller: &coordinator,
        now: &now,
    };
    let before = tasks(&store, &key).await;
    let refused = bulk::bulk_assign(
        store.pool(),
        &[item(&before, "w", &key), item(&before, "c1", &key)],
        assign(&nurse_b),
        RECORDED,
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
    bulk::bulk_assign(
        store.pool(),
        &[item(&before, "c1", &key), item(&before, "c2", &key)],
        assign(&nurse_b),
        RECORDED,
    )
    .await
    .unwrap();
    let assigned = tasks(&store, &key).await;
    bulk::bulk_assign(
        store.pool(),
        &[item(&assigned, "c1", &key), item(&assigned, "c2", &key)],
        assign(&nurse_c),
        RECORDED,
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

#[tokio::test]
async fn a_list_that_is_empty_or_names_a_task_twice_is_refused() {
    if !admitted("a_list_that_is_empty_or_names_a_task_twice_is_refused") {
        return;
    }
    let (store, key, _containers) = activated().await;
    assert!(matches!(
        commence(&store, &[]).await,
        Err(BulkError::List(BulkRefusal::Empty))
    ));
    let before = tasks(&store, &key).await;
    assert!(matches!(
        commence(
            &store,
            &[item(&before, "c1", &key), item(&before, "c1", &key)]
        )
        .await,
        Err(BulkError::List(BulkRefusal::Twice(1)))
    ));
    assert_eq!(before, tasks(&store, &key).await);
}
