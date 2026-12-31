// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A discretionary item added to a running group with its actor, and a
//! sequential group reaching it after its open members (PROC 2.0.0 draft,
//! "Discretionary items").

use ferrotask_engine::execution::Act;
use ferrotask_engine::group::discretionary::{AdditionRefusal, Performs, Requester};
use ferrotask_store::execution;
use ferrotask_store::executor::addition::Addition;
use ferrotask_store::executor::{self, ExecutorError};
use ferrotask_store::history::{self};
use ferrotask_store::scope;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use openehr_proc::draft::proc_2_0::definition::discretionary_item::DiscretionaryItem;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde_json::json;
use uuid::Uuid;

use crate::support::{admitted, login_as, migrated};

use super::{
    EXECUTION, activate, at, create, group, items, kinds, nurse, recording, sequential, task,
    work_plan,
};

pub(super) fn offer() -> DiscretionaryItem {
    serde_json::from_value(json!({
        "_type": "DISCRETIONARY_ITEM",
        "item": task("extra")
    }))
    .unwrap()
}

/// The group execution `body` of [`EXECUTION`].
pub(super) async fn body(store: &Store, key: &SubjectKey) -> Uuid {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::GroupExecution(group) if group.item_id == "body" => {
                Some(execution::uuid(&group.uid).unwrap())
            }
            _ => None,
        })
        .unwrap()
}

/// The row version of the live scope of the group execution `group`.
pub(super) async fn scope_version(store: &Store, group: Uuid) -> i64 {
    let mut conn = store.pool().acquire().await.unwrap();
    scope::live_of(&mut conn, EXECUTION, group)
        .await
        .unwrap()
        .unwrap()
        .row_version
}

pub(super) async fn add(
    store: &Store,
    ordering: &GroupOrdering,
    key: &SubjectKey,
) -> Result<(), ExecutorError> {
    let group = body(store, key).await;
    let read = scope_version(store, group).await;
    add_at(store, ordering, key, read).await
}

/// Adds [`offer`] to the body of [`EXECUTION`] as of the scope row version
/// `read`.
pub(super) async fn add_at(
    store: &Store,
    ordering: &GroupOrdering,
    key: &SubjectKey,
    read: i64,
) -> Result<(), ExecutorError> {
    let (caller, at, offer) = (nurse(), at(), offer());
    let group = body(store, key).await;
    executor::addition::add_discretionary(
        store.pool(),
        Addition {
            group,
            ordering,
            offer: &offer,
            scope_version: read,
            requester: Requester {
                roles: &[],
                performs_group: Performs::Group,
            },
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        recording(key),
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn a_discretionary_addition_is_stored_with_its_actor() {
    if !admitted("a_discretionary_addition_is_stored_with_its_actor") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = work_plan(&group("body", "parallel", &[task("a")]));
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();

    let read = scope_version(&store, body(&store, &key).await).await;
    add_at(&store, &GroupOrdering::Parallel, &key, read)
        .await
        .unwrap();
    assert!(
        matches!(
            add_at(&store, &GroupOrdering::Parallel, &key, read).await,
            Err(ExecutorError::Scope(scope::ScopeError::Conflict { .. }))
        ),
        "a second addition from the same read of the group's scope is refused"
    );
    assert_eq!(
        vec![
            ("a".to_owned(), None, false),
            ("body".to_owned(), None, false),
            ("extra".to_owned(), None, true)
        ],
        items(&store, &key).await,
        "a parallel group reaches the added item at once, marked discretionary"
    );
    let rows = history::rows(store.pool(), EXECUTION).await.unwrap();
    let event = rows
        .iter()
        .filter_map(|row| history::decode(&row.event_kind, &row.body).ok().flatten())
        .find_map(|event| match event {
            ExecutionEvent::RecordEvent(event)
                if event
                    .change
                    .as_deref()
                    .is_some_and(|change| change.get("added_items").is_some()) =>
            {
                Some(event)
            }
            _ => None,
        })
        .expect("the addition is recorded");
    assert_eq!(
        json!(["extra"]),
        event.change.as_deref().unwrap()["added_items"]
    );
    assert_eq!(
        Some(nurse().actor),
        event.actor.map(|actor| *actor),
        "the event names the performer who added the item"
    );
    assert_eq!(
        "RECORD_EVENT",
        rows.last().unwrap().event_kind,
        "the added item's creation follows the addition"
    );
    let body = body(&store, &key).await;
    let mut conn = store.pool().acquire().await.unwrap();
    let group = execution::item(&mut conn, body, Some(&key)).await.unwrap();
    let ItemExecution::GroupExecution(group) = group.record else {
        panic!("the body is a group execution");
    };
    assert_eq!(Some(vec!["extra".to_owned()]), group.added_items);

    assert!(
        matches!(
            add(&store, &GroupOrdering::Parallel, &key).await,
            Err(ExecutorError::Addition(AdditionRefusal::LimitReached(1)))
        ),
        "an offer with no max_additions is added once"
    );
}

#[tokio::test]
async fn a_sequential_group_reaches_an_added_item_after_its_open_members() {
    if !admitted("a_sequential_group_reaches_an_added_item_after_its_open_members") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    add(&store, &GroupOrdering::Sequential, &key).await.unwrap();
    assert_eq!(
        vec![
            ("a".to_owned(), None, false),
            ("body".to_owned(), None, false)
        ],
        items(&store, &key).await,
        "the added item waits behind the open member (rule E2)"
    );
    assert_eq!(
        Some("RECORD_EVENT GROUP_EXECUTION"),
        kinds(&store, &key).await.last().map(String::as_str)
    );
}
