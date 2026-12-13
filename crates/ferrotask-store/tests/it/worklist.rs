// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The open tasks the worklist offers, read through the store
//! (`docs/architecture.md` section 7.7): the keys of the tasks a caller
//! sees by role are located before any record opens, and a page holds only
//! the tasks under the keys the caller passes, in the states asked for.
//! Each case says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::worklist::{self, Definitions, Selection, Viewing};
use ferrotask_testkit::containers::Postgres;
use openehr_proc::draft::proc_2_0::execution::task_state::TaskState;
use openehr_proc::draft::proc_2_0::execution::worklist_filter::WorklistFilter;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::json;
use uuid::Uuid;

use crate::executor::{group, work_plan};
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

fn nurse() -> DvCodedText {
    serde_json::from_value(json!({
        "_type": "DV_CODED_TEXT", "value": "nurse",
        "defining_code": {"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "nurse"}
    }))
    .unwrap()
}

fn no_filter() -> WorklistFilter {
    serde_json::from_value(json!({"_type": "WORKLIST_FILTER"})).unwrap()
}

/// The store with a nurse's task seeded available in an individual's
/// execution, underway with a focus in a group's, and completed in a third,
/// with the two subject keys and the definitions of the open tasks.
async fn seeded() -> (Seeded, SubjectKey, SubjectKey, Definitions) {
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let performed = json!({
        "_type": "PERFORMABLE_TASK",
        "id": "t1",
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": "t1"},
        "required": true,
        "performer": {"_type": "PERFORMER_SPEC", "roles": [nurse()]}
    });
    records::definition_of(&store, &work_plan(&group("body", "parallel", &[performed]))).await;
    let individual = crate::support::subject_key();
    let focused = crate::support::subject_key();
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
    let definitions = worklist::definitions(store.pool(), &OPEN).await.unwrap();
    (
        Seeded {
            _postgres: postgres,
            store,
        },
        individual,
        focused,
        definitions,
    )
}

/// The seeded store and the container it runs in.
struct Seeded {
    _postgres: Postgres,
    store: Store,
}

fn kek() -> Kek {
    Kek::new("kek-suite", &[0x4b; 32]).unwrap()
}

fn me() -> PartyProxy {
    PartyProxy::PartySelf(PartySelf { external_ref: None })
}

#[tokio::test]
async fn the_keys_of_the_tasks_a_caller_sees_are_located_before_a_record_opens() {
    if !admitted("the_keys_of_the_tasks_a_caller_sees_are_located_before_a_record_opens") {
        return;
    }
    let (seeded, individual, focused, definitions) = seeded().await;
    let store = &seeded.store;
    let nobody = Viewing::new(&kek(), &me(), &[]).unwrap();
    assert_eq!(
        BTreeSet::new(),
        worklist::located(store.pool(), &definitions, &OPEN, &nobody)
            .await
            .unwrap(),
        "a caller with no role the performer names and no claim is asked about no key"
    );
    let viewing = Viewing::new(&kek(), &me(), &[nurse()]).unwrap();
    assert_eq!(
        BTreeSet::from([individual.key_id(), focused.key_id()]),
        worklist::located(store.pool(), &definitions, &OPEN, &viewing)
            .await
            .unwrap(),
        "a completed task is not offered"
    );
}

#[tokio::test]
async fn a_page_opens_only_the_tasks_under_the_keys_passed_in_the_states_asked_for() {
    if !admitted("a_page_opens_only_the_tasks_under_the_keys_passed_in_the_states_asked_for") {
        return;
    }
    let (seeded, individual, focused, definitions) = seeded().await;
    let store = &seeded.store;
    let kek = kek();
    let viewing = Viewing::new(&kek, &me(), &[nurse()]).unwrap();
    let filter = no_filter();
    let none = BTreeMap::new();
    let selection = |keys, states| Selection {
        filter: &filter,
        states,
        viewing: &viewing,
        kek: &kek,
        keys,
        offset: 0,
        limit: 10,
    };
    let unread = worklist::page(store.pool(), &definitions, &selection(&none, &OPEN))
        .await
        .unwrap();
    assert_eq!(
        (0, true),
        (unread.total, unread.offerings.is_empty()),
        "an individual's execution and a focused task stay unread without their keys"
    );

    let focused_key_id = focused.key_id();
    let keys = BTreeMap::from([
        (individual.key_id(), individual),
        (focused.key_id(), focused),
    ]);
    let page = worklist::page(store.pool(), &definitions, &selection(&keys, &OPEN))
        .await
        .unwrap();
    assert_eq!(2, page.total);
    let tasks: Vec<_> = page
        .order
        .iter()
        .map(|(at, index)| &page.offerings[*at].tasks[*index])
        .collect();
    let uids: BTreeSet<String> = tasks
        .iter()
        .map(|open| open.task.uid.value().to_owned())
        .collect();
    assert_eq!(
        BTreeSet::from([task_of(INDIVIDUAL).to_string(), task_of(GROUP).to_string()]),
        uids
    );
    let group_task = tasks
        .iter()
        .find(|open| open.task.uid.value() == task_of(GROUP).to_string())
        .unwrap();
    assert_eq!(Some(focused_key_id), group_task.key_id);
    assert!(
        page.offerings
            .iter()
            .all(|offering| offering.proposals.is_empty() && offering.holds.is_empty())
    );
    let available_only = worklist::page(
        store.pool(),
        &definitions,
        &selection(&keys, &[TaskState::Available]),
    )
    .await
    .unwrap();
    assert_eq!(
        1, available_only.total,
        "only the states asked for are read"
    );
}
