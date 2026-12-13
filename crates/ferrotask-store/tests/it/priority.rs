// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The A2b worklist priority through the store (`docs/architecture.md`
//! sections 8.1, 10.1 and 10.2): an unattended act sets its code on every
//! open task of the subject with the priority each held before, a revert
//! sets that priority back with a `priority_set` event naming its cause, a
//! clinician's reset pins a task until a clinician clears the pin, and the
//! reset and the pin clear are journalled. Each case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.

use ferrotask_engine::automation::run::RevertCause;
use ferrotask_engine::worklist::Priority;
use ferrotask_store::execution;
use ferrotask_store::history;
use ferrotask_store::journal::EntryType;
use ferrotask_store::priority::{self, Applying, PriorityError, Reset, Reverted, Reverting};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use jiff::ZonedDateTime;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use uuid::Uuid;

use crate::executor::{EXECUTION, activate, create, group, task, work_plan};
use crate::journal_sink::{UNREAD, application};
use crate::records::EHR;
use crate::support::{admitted, application_store};

pub(crate) fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

pub(crate) fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

pub(crate) fn party(name: &str) -> PartyProxy {
    PartyProxy::PartyIdentified(
        PartyIdentifiedData {
            external_ref: None,
            name: Some(name.to_owned()),
            identifiers: None,
        }
        .into(),
    )
}

pub(crate) fn at(text: &str) -> ZonedDateTime {
    text.parse().unwrap()
}

/// A migrated store's application role with [`EXECUTION`] of a plan whose
/// two parallel tasks `t1` and `t2` are available, sealed under the
/// subject key of [`EHR`].
pub(crate) async fn activated() -> (Store, SubjectKey, impl Sized) {
    let (postgres, owner, store) = application_store().await;
    let key = subject::key_for(store.pool(), EHR, &lookup(), &kek())
        .await
        .unwrap();
    let plan = work_plan(&group("body", "parallel", &[task("t1"), task("t2")]));
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    (store, key, (postgres, owner))
}

/// The tasks `t1` and `t2` by item id, with their priorities.
pub(crate) async fn priorities(
    store: &Store,
    key: &SubjectKey,
) -> Vec<(String, Option<String>, Uuid)> {
    let mut conn = store.pool().acquire().await.unwrap();
    let mut found: Vec<_> = execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) => Some((
                task.item_id.clone(),
                task.priority
                    .as_deref()
                    .map(|code| code.defining_code.code_string.clone()),
                execution::uuid(&task.uid).unwrap(),
            )),
            ItemExecution::GroupExecution(_) => None,
        })
        .collect();
    found.sort();
    found
}

pub(crate) fn codes(found: &[(String, Option<String>, Uuid)]) -> Vec<(&str, Option<&str>)> {
    found
        .iter()
        .map(|(item, code, _)| (item.as_str(), code.as_deref()))
        .collect()
}

async fn act(store: &Store, key: &SubjectKey, code: Priority) -> Vec<Uuid> {
    let now = at("2027-01-04T13:00:00+00:00[UTC]");
    let service = party("ferrotask-service");
    let definition = crate::records::definition(store).await;
    let mut tx = store.pool().begin().await.unwrap();
    let set = priority::apply(
        &mut tx,
        &Applying {
            subject: key,
            code,
            artefact_hash: &definition,
            grant_id: 7,
            template_hashes: &[[0x0c; 32]],
            decision_record: "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9fd701",
            now: &now,
            service: &service,
            data_category: "default",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    set
}

async fn reset(store: &Store, item: Uuid, to: Option<Priority>) -> Result<i64, PriorityError> {
    let now = at("2027-01-04T13:30:00+00:00[UTC]");
    let nurse = party("nurse-a");
    let mut tx = store.pool().begin().await.unwrap();
    let appended = priority::reset(
        &mut tx,
        &kek(),
        application(),
        UNREAD,
        &Reset {
            task: item,
            priority: to,
            performer: &nurse,
            by: "nurse-a",
            now: &now,
            data_category: "default",
        },
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(appended.seq)
}

async fn clear(store: &Store, item: Uuid) -> Result<i64, PriorityError> {
    let mut tx = store.pool().begin().await.unwrap();
    let appended = priority::clear_pin(&mut tx, application(), UNREAD, item, "nurse-b").await?;
    tx.commit().await.unwrap();
    Ok(appended.seq)
}

pub(crate) async fn kinds(
    store: &Store,
    item: Uuid,
) -> Vec<(String, Option<String>, Option<String>, bool)> {
    sqlx::query_as(
        "SELECT kind, priority, prior_priority, pins FROM worklist_priority \
         WHERE task_execution_id = $1 ORDER BY priority_id",
    )
    .bind(item)
    .fetch_all(store.pool())
    .await
    .unwrap()
}

async fn priority_events(store: &Store) -> usize {
    history::rows(store.pool(), EXECUTION)
        .await
        .unwrap()
        .iter()
        .filter(|row| row.event_kind == "STRUCTURE_EVENT")
        .count()
}

#[tokio::test]
async fn an_unattended_act_sets_every_open_task_of_the_subject_with_its_prior_priority() {
    if !admitted("an_unattended_act_sets_every_open_task_of_the_subject_with_its_prior_priority") {
        return;
    }
    let (store, key, _containers) = activated().await;
    let before = priority_events(&store).await;
    let set = act(&store, &key, Priority::Urgent).await;
    assert_eq!(2, set.len());
    let found = priorities(&store, &key).await;
    assert_eq!(
        vec![("t1", Some("urgent")), ("t2", Some("urgent"))],
        codes(&found)
    );
    assert_eq!(
        before + 2,
        priority_events(&store).await,
        "one priority_set per task"
    );
    assert_eq!(
        vec![("value".to_owned(), Some("urgent".to_owned()), None, false)],
        kinds(&store, found[0].2).await
    );
    assert_eq!(
        Vec::<Uuid>::new(),
        act(&store, &key, Priority::Urgent).await,
        "the same code again changes nothing"
    );
    act(&store, &key, Priority::Stat).await;
    assert_eq!(
        Some("urgent".to_owned()),
        kinds(&store, found[0].2).await[1].2,
        "the next act records the priority before it"
    );
}

#[tokio::test]
async fn a_revert_sets_back_the_prior_priority_and_names_its_cause() {
    if !admitted("a_revert_sets_back_the_prior_priority_and_names_its_cause") {
        return;
    }
    let (store, key, _containers) = activated().await;
    act(&store, &key, Priority::Urgent).await;
    let found = priorities(&store, &key).await;
    reset(&store, found[1].2, Some(Priority::Stat))
        .await
        .unwrap();
    let mut conn = store.pool().acquire().await.unwrap();
    let live = priority::live_values(&mut conn).await.unwrap();
    drop(conn);
    assert_eq!(1, live.len(), "a reset task's value is no longer live");
    assert_eq!(found[0].2, live[0].task);
    assert_eq!((Priority::Urgent, None), (live[0].code, live[0].prior));
    let now = at("2027-01-04T14:00:00+00:00[UTC]");
    let service = party("ferrotask-service");
    let mut tx = store.pool().begin().await.unwrap();
    let done = priority::revert(
        &mut tx,
        &kek(),
        &Reverting {
            value: &live[0],
            cause: RevertCause::Halt,
            now: &now,
            service: &service,
            data_category: "default",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(Reverted::SetBack, done);
    assert_eq!(
        vec![("t1", None), ("t2", Some("stat"))],
        codes(&priorities(&store, &key).await),
        "the act's value goes and the clinician's stays"
    );
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT kind, cause FROM worklist_priority WHERE task_execution_id = $1 ORDER BY priority_id",
    )
    .bind(found[0].2)
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(
        vec![
            ("value".to_owned(), None),
            ("revert".to_owned(), Some("halt".to_owned()))
        ],
        rows
    );
    let mut conn = store.pool().acquire().await.unwrap();
    assert_eq!(
        0,
        priority::live_values(&mut conn).await.unwrap().len(),
        "a reverted act is reverted once"
    );
}

#[tokio::test]
async fn a_pinned_task_takes_no_value_until_a_clinician_clears_the_pin() {
    if !admitted("a_pinned_task_takes_no_value_until_a_clinician_clears_the_pin") {
        return;
    }
    let (store, key, _containers) = activated().await;
    act(&store, &key, Priority::Urgent).await;
    let found = priorities(&store, &key).await;
    let t1 = found[0].2;
    reset(&store, t1, Some(Priority::Routine)).await.unwrap();
    assert_eq!(
        Some(&("reset".to_owned(), None, None, true)),
        kinds(&store, t1).await.last(),
        "a reset carries no value and pins"
    );
    act(&store, &key, Priority::Stat).await;
    assert_eq!(
        vec![("t1", Some("routine")), ("t2", Some("stat"))],
        codes(&priorities(&store, &key).await),
        "a recomputation never sets a pinned task"
    );
    clear(&store, t1).await.unwrap();
    act(&store, &key, Priority::Asap).await;
    assert_eq!(
        vec![("t1", Some("asap")), ("t2", Some("asap"))],
        codes(&priorities(&store, &key).await)
    );
    let journalled: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM worklist_priority WHERE task_execution_id = $1 \
         AND kind IN ('reset', 'pin_clear') AND journal_entry IS NOT NULL",
    )
    .bind(t1)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(2, journalled, "the reset and the pin clear are journalled");
}

#[tokio::test]
async fn a_reset_needs_an_automated_priority_and_a_clear_needs_a_pin() {
    if !admitted("a_reset_needs_an_automated_priority_and_a_clear_needs_a_pin") {
        return;
    }
    let (store, key, _containers) = activated().await;
    let t1 = priorities(&store, &key).await[0].2;
    assert!(matches!(
        reset(&store, t1, Some(Priority::Stat)).await,
        Err(PriorityError::NotAutomated)
    ));
    act(&store, &key, Priority::Urgent).await;
    assert!(matches!(
        clear(&store, t1).await,
        Err(PriorityError::NotPinned)
    ));
}

/// Replays a reset or pin clear entry of `kind` for the task `item` under
/// the journal entry hash `hash`.
async fn replayed(store: &Store, kind: EntryType, item: Uuid, hash: u8) -> bool {
    let definition = crate::records::definition(store).await;
    let entry = serde_json::json!({
        "type": kind.name(),
        "execution": EXECUTION,
        "task": item,
        "artefact_hash": hex::encode(definition),
        "decision_record": "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9fd701",
        "priority": null,
        "by": "nurse-c"
    });
    let raw = serde_json::value::RawValue::from_string(entry.to_string()).unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    let applied = priority::replay(&mut tx, kind, &raw, &[hash; 32])
        .await
        .unwrap();
    tx.commit().await.unwrap();
    applied
}

#[tokio::test]
async fn a_replayed_reset_pins_again_and_a_replayed_clear_ends_the_pin() {
    if !admitted("a_replayed_reset_pins_again_and_a_replayed_clear_ends_the_pin") {
        return;
    }
    let (store, key, _containers) = activated().await;
    act(&store, &key, Priority::Urgent).await;
    let t1 = priorities(&store, &key).await[0].2;
    assert!(replayed(&store, EntryType::PriorityReset, t1, 0xa1).await);
    let mut conn = store.pool().acquire().await.unwrap();
    assert!(
        priority::pinned(&mut conn, t1).await.unwrap(),
        "the reset pins again"
    );
    drop(conn);
    assert!(replayed(&store, EntryType::PinClear, t1, 0xa2).await);
    let mut conn = store.pool().acquire().await.unwrap();
    assert!(
        !priority::pinned(&mut conn, t1).await.unwrap(),
        "the clear ends the pin again"
    );
    drop(conn);
    assert!(
        !replayed(&store, EntryType::PinClear, Uuid::from_u128(5), 0xa3).await,
        "a task the restored store holds no row of is recorded and changes nothing"
    );
}
