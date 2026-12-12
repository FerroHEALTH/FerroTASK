// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The open tasks the worklist offers, read through the store
//! (`docs/architecture.md` section 7.7): every execution with an open task
//! is located with the keys that seal it before any record opens, and an
//! execution or task sealed under a key the caller does not pass stays
//! unread. Each case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

use std::collections::BTreeMap;

use ferrotask_store::seal::SubjectKey;
use ferrotask_store::worklist::{self, Located};
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use uuid::Uuid;

use crate::executor::{group, task, work_plan};
use crate::records::{self, seed_with, task_of};
use crate::support::{admitted, login_as, migrated};

const INDIVIDUAL: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0b01);
const GROUP: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0b02);
const DONE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0b03);

const OPEN: [TaskState; 3] = [
    TaskState::Available,
    TaskState::Underway,
    TaskState::Suspended,
];

#[tokio::test]
async fn every_open_task_is_located_with_its_keys_and_read_only_under_them() {
    if !admitted("every_open_task_is_located_with_its_keys_and_read_only_under_them") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    records::definition_of(
        &store,
        &work_plan(&group("body", "sequential", &[task("t1")])),
    )
    .await;
    let individual = SubjectKey::generate().unwrap();
    let focused = SubjectKey::generate().unwrap();
    seed_with(
        &store,
        INDIVIDUAL,
        Some(&individual),
        "available",
        true,
        false,
    )
    .await;
    seed_with(&store, GROUP, Some(&focused), "underway", false, true).await;
    seed_with(&store, DONE, None, "completed", false, false).await;

    let located = worklist::located(store.pool(), &OPEN).await.unwrap();
    assert_eq!(
        vec![
            Located {
                execution_id: INDIVIDUAL,
                key_id: Some(individual.key_id()),
                task_keys: Vec::new(),
            },
            Located {
                execution_id: GROUP,
                key_id: None,
                task_keys: vec![focused.key_id()],
            },
        ],
        located,
        "a completed task is not offered, and a task naming no patient is in the clear"
    );

    let none = BTreeMap::new();
    assert_eq!(
        None,
        worklist::offering(store.pool(), INDIVIDUAL, &none, &OPEN)
            .await
            .unwrap(),
        "an individual's execution stays unread without its key"
    );
    let group = worklist::offering(store.pool(), GROUP, &none, &OPEN)
        .await
        .unwrap()
        .unwrap();
    assert!(
        group.tasks.is_empty(),
        "a task sealed under a key not passed stays unread"
    );

    let focused_key_id = focused.key_id();
    let keys = BTreeMap::from([
        (individual.key_id(), individual),
        (focused.key_id(), focused),
    ]);
    let offered = worklist::offering(store.pool(), INDIVIDUAL, &keys, &OPEN)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(1, offered.tasks.len());
    assert_eq!(
        task_of(INDIVIDUAL).to_string(),
        offered.tasks[0].task.uid.value()
    );
    assert_eq!("t1", offered.tasks[0].task.item_id);
    let group = worklist::offering(store.pool(), GROUP, &keys, &OPEN)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(1, group.tasks.len());
    assert_eq!(Some(focused_key_id), group.tasks[0].key_id);
    assert!(group.proposals.is_empty() && group.holds.is_empty());
    let underway_only = worklist::offering(store.pool(), GROUP, &keys, &[TaskState::Available])
        .await
        .unwrap()
        .unwrap();
    assert!(
        underway_only.tasks.is_empty(),
        "only the states asked for are read"
    );
}
