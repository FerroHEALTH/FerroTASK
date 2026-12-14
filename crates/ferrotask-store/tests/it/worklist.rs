// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The open tasks the worklist offers, read through the store
//! (`docs/architecture.md` section 7.7): the keys of the tasks a caller
//! sees by role are located before any record opens; a page holds the
//! tasks the caller sees in the states asked for, held to a compartment's
//! keys when it names one, counts them only when asked, leaves a task out
//! once an erasure removed its key, and opens only the keys of its own
//! tasks.
//! Each case says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::collections::BTreeSet;

use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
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

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn nurse() -> DvCodedText {
    serde_json::from_value(json!({
        "_type": "DV_CODED_TEXT", "value": "nurse",
        "defining_code": {"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "nurse"}
    }))
    .unwrap()
}

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn no_filter() -> WorklistFilter {
    serde_json::from_value(json!({"_type": "WORKLIST_FILTER"})).unwrap()
}

/// The store with a nurse's task seeded available in an individual's
/// execution, underway with a focus in a group's, and completed in a third,
/// with the two subject keys and the definitions of the open tasks.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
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
    let individual = stored_key(&store, "ehr-individual").await;
    let focused = stored_key(&store, "ehr-focused").await;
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
            owner,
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
    owner: Store,
    store: Store,
}

impl Seeded {
    /// The owner's pool, which an erasure's deletion runs as here.
    fn owner_pool(&self) -> &sqlx::PgPool {
        self.owner.pool()
    }
}

fn kek() -> Kek {
    Kek::new("kek-suite", &[0x4b; 32]).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

/// The subject key of `ehr_id`, made and stored as a commit makes it.
async fn stored_key(store: &Store, ehr_id: &str) -> SubjectKey {
    subject::key_for(store.pool(), ehr_id, &lookup(), &kek())
        .await
        .unwrap()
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

/// The uids of a page's tasks.
fn uids(page: &worklist::Page) -> BTreeSet<String> {
    page.order
        .iter()
        .map(|(at, index)| {
            page.offerings[*at].tasks[*index]
                .task
                .uid
                .value()
                .to_owned()
        })
        .collect()
}

#[tokio::test]
async fn a_page_holds_the_tasks_a_caller_sees_held_to_a_compartment_and_counted_when_asked() {
    if !admitted(
        "a_page_holds_the_tasks_a_caller_sees_held_to_a_compartment_and_counted_when_asked",
    ) {
        return;
    }
    let (seeded, individual, focused, definitions) = seeded().await;
    let store = &seeded.store;
    let kek = kek();
    let viewing = Viewing::new(&kek, &me(), &[nurse()]).unwrap();
    let filter = no_filter();
    let selection = |compartment, states, count| Selection {
        filter: &filter,
        states,
        viewing: &viewing,
        kek: &kek,
        compartment,
        after: None,
        limit: 10,
        count,
    };
    let page = worklist::page(store.pool(), &definitions, &selection(None, &OPEN, true))
        .await
        .unwrap();
    assert_eq!(Some(2), page.total);
    assert_eq!(
        BTreeSet::from([task_of(INDIVIDUAL).to_string(), task_of(GROUP).to_string()]),
        uids(&page)
    );
    assert_eq!(
        BTreeSet::from([individual.key_id(), focused.key_id()]),
        page.keys.keys().copied().collect::<BTreeSet<_>>(),
        "the page opens the keys of its own tasks"
    );
    let group_task = page
        .order
        .iter()
        .map(|(at, index)| &page.offerings[*at].tasks[*index])
        .find(|open| open.task.uid.value() == task_of(GROUP).to_string())
        .unwrap();
    assert_eq!(Some(focused.key_id()), group_task.key_id);
    assert!(
        page.offerings
            .iter()
            .all(|offering| offering.proposals.is_empty() && offering.holds.is_empty())
    );
    let uncounted = worklist::page(store.pool(), &definitions, &selection(None, &OPEN, false))
        .await
        .unwrap();
    assert_eq!(None, uncounted.total, "a page counts only when asked");
    assert_eq!(uids(&page), uids(&uncounted));

    let own = [individual.key_id()];
    let confined = worklist::page(
        store.pool(),
        &definitions,
        &selection(Some(&own), &OPEN, true),
    )
    .await
    .unwrap();
    assert_eq!(
        (Some(1), BTreeSet::from([task_of(INDIVIDUAL).to_string()])),
        (confined.total, uids(&confined)),
        "a compartment holds the page to its EHR's keys"
    );
    let nowhere = worklist::page(
        store.pool(),
        &definitions,
        &selection(Some(&[]), &OPEN, true),
    )
    .await
    .unwrap();
    assert_eq!(
        (Some(0), true, true),
        (
            nowhere.total,
            nowhere.offerings.is_empty(),
            nowhere.keys.is_empty()
        ),
        "a compartment of no EHR sees nothing and opens no key"
    );

    let available_only = worklist::page(
        store.pool(),
        &definitions,
        &selection(None, &[TaskState::Available], true),
    )
    .await
    .unwrap();
    assert_eq!(
        Some(1),
        available_only.total,
        "only the states asked for are read"
    );
}

#[tokio::test]
async fn a_task_whose_key_an_erasure_removed_leaves_no_trace_in_the_count_or_the_page() {
    if !admitted("a_task_whose_key_an_erasure_removed_leaves_no_trace_in_the_count_or_the_page") {
        return;
    }
    let (seeded, _individual, focused, definitions) = seeded().await;
    let store = &seeded.store;
    let kek = kek();
    let viewing = Viewing::new(&kek, &me(), &[nurse()]).unwrap();
    let filter = no_filter();
    let selection = Selection {
        filter: &filter,
        states: &OPEN,
        viewing: &viewing,
        kek: &kek,
        compartment: None,
        after: None,
        limit: 10,
        count: true,
    };
    sqlx::query("DELETE FROM subject_key WHERE key_id = $1")
        .bind(focused.key_id())
        .execute(seeded.owner_pool())
        .await
        .unwrap();
    let erased = worklist::page(store.pool(), &definitions, &selection)
        .await
        .unwrap();
    assert_eq!(
        (Some(1), BTreeSet::from([task_of(INDIVIDUAL).to_string()])),
        (erased.total, uids(&erased)),
        "a task whose key an erasure removed leaves no trace in the count or the page"
    );
}

#[tokio::test]
async fn a_page_opens_no_more_subject_keys_than_it_holds_tasks() {
    if !admitted("a_page_opens_no_more_subject_keys_than_it_holds_tasks") {
        return;
    }
    let (seeded, _individual, _focused, _definitions) = seeded().await;
    let store = &seeded.store;
    for index in 0..30_u128 {
        let execution = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0c00 + index);
        let key = stored_key(store, &format!("ehr-{index}")).await;
        seed_with(store, execution, Some(&key), "available", true, false).await;
    }
    let definitions = worklist::definitions(store.pool(), &OPEN).await.unwrap();
    let kek = kek();
    let viewing = Viewing::new(&kek, &me(), &[nurse()]).unwrap();
    let filter = no_filter();
    for limit in [5, 20] {
        let page = worklist::page(
            store.pool(),
            &definitions,
            &Selection {
                filter: &filter,
                states: &OPEN,
                viewing: &viewing,
                kek: &kek,
                compartment: None,
                after: None,
                limit,
                count: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(Some(32), page.total);
        assert_eq!(limit, page.order.len());
        assert!(
            page.keys.len() <= limit,
            "a page of {limit} of 32 tasks opens {} subject keys",
            page.keys.len()
        );
    }
}
