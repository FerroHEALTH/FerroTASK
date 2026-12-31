// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Allocation through the store's [`allocation::apply`] and the lapse of
//! an inactive claim (`docs/architecture.md` section 7.7): a claim arms a
//! lapse timer in the task's scope, which clears the owner of a task still
//! `available` once it fires, a release disarms it, a claim made again
//! arms its own, and a started task keeps its owner. Each case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

use std::sync::Arc;

use ferrotask_engine::allocation::{Caller, Match, Operation, Rights};
use ferrotask_store::allocation::{self, AllocationError, LAPSE_KIND, Request};
use ferrotask_store::execution;
use ferrotask_store::history;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use jiff::{SignedDuration, ZonedDateTime};
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde_json::json;
use uuid::Uuid;

use crate::executor::{EXECUTION, activate, create, group, task, work_plan};
use crate::support::{admitted, login_as, migrated};
use crate::timing::{fire, recording};

/// The claim time the cases run with.
const LAPSE: SignedDuration = SignedDuration::from_hours(4);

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

fn nurse(id: &str) -> Caller {
    Caller::Person {
        party: party(id),
        rights: Rights::default(),
    }
}

/// A plan of one task `t1` a nurse performs.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn plan() -> WorkPlan {
    let mut t1 = task("t1");
    t1["performer"] = json!({
        "_type": "PERFORMER_SPEC",
        "roles": [{
            "_type": "DV_CODED_TEXT", "value": "nurse",
            "defining_code": {"_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
                "code_string": "nurse"}
        }]
    });
    work_plan(&group("body", "sequential", &[t1]))
}

fn at(text: &str) -> ZonedDateTime {
    text.parse().unwrap()
}

/// A migrated store's application role with [`EXECUTION`] of [`plan`]
/// activated at 12:00 and its task `t1` available, and the subject's key.
async fn activated() -> (Store, Arc<SubjectKey>, impl Sized) {
    let (postgres, owner) = migrated().await;
    let plan = plan();
    crate::records::artefact(&owner, &plan).await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    crate::records::definition(&store).await;
    let key = crate::support::subject_key(&store).await;
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    (store, Arc::new(key), (postgres, owner))
}

/// The task `t1` with its row version.
async fn t1(store: &Store, key: &SubjectKey) -> (TaskExecution, i64, Uuid) {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) if task.item_id == "t1" => {
                let uid = execution::uuid(&task.uid).unwrap();
                Some((*task, stored.row_version, uid))
            }
            _ => None,
        })
        .unwrap()
}

/// `operation` by `caller` on `t1` at `now`, with the claim time
/// `lapse_after`.
async fn allocate(
    store: &Store,
    key: &SubjectKey,
    caller: &Caller,
    operation: Operation,
    now: &str,
    lapse_after: Option<SignedDuration>,
) -> Result<allocation::Allocated, AllocationError> {
    let (_, row_version, uid) = t1(store, key).await;
    let now = at(now);
    allocation::apply(
        store.pool(),
        uid,
        row_version,
        recording(key),
        Request {
            caller,
            now: &now,
            lapse_after,
        },
        |_, performer| {
            assert!(performer.is_some(), "t1's performer is given to the choice");
            operation
        },
    )
    .await
}

/// The live lapse timers' due instants.
async fn lapses(store: &Store) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT to_char(due_at AT TIME ZONE 'UTC', 'HH24:MI') FROM timer \
         WHERE kind = $1 AND fired_at IS NULL AND disarmed_at IS NULL ORDER BY due_at",
    )
    .bind(LAPSE_KIND)
    .fetch_all(store.pool())
    .await
    .unwrap()
}

/// The kinds of the newest `n` history rows of [`EXECUTION`].
async fn newest(store: &Store, n: usize) -> Vec<String> {
    let rows = history::rows(store.pool(), EXECUTION).await.unwrap();
    rows.iter()
        .rev()
        .take(n)
        .rev()
        .map(|row| row.event_kind.clone())
        .collect()
}

#[tokio::test]
async fn an_inactive_claim_lapses_once_its_time_has_passed() {
    if !admitted("an_inactive_claim_lapses_once_its_time_has_passed") {
        return;
    }
    let (store, key, _containers) = activated().await;
    allocate(
        &store,
        &key,
        &nurse("nurse-a"),
        Operation::Claim(Match::Matches),
        "2027-01-04T12:30:00+00:00[UTC]",
        Some(LAPSE),
    )
    .await
    .unwrap();
    assert_eq!(vec!["16:30".to_owned()], lapses(&store).await);
    assert_eq!(
        Some(party("nurse-a")),
        t1(&store, &key).await.0.owner.map(|o| *o)
    );

    assert!(
        fire(&store, &key, "replica-a", "2027-01-04T16:29:00Z")
            .await
            .is_empty(),
        "the claim holds until its time has passed"
    );
    assert_eq!(
        vec![LAPSE_KIND.to_owned()],
        fire(&store, &key, "replica-a", "2027-01-04T16:30:00Z").await
    );
    let (task, _, _) = t1(&store, &key).await;
    assert_eq!(None, task.owner, "the lapse clears the owner");
    assert_eq!("available", task.state.as_str(), "and moves no state");
    assert_eq!(vec!["ALLOCATION_EVENT".to_owned()], newest(&store, 1).await);
}

#[tokio::test]
async fn a_release_disarms_the_lapse_and_a_new_claim_arms_its_own() {
    if !admitted("a_release_disarms_the_lapse_and_a_new_claim_arms_its_own") {
        return;
    }
    let (store, key, _containers) = activated().await;
    let a = nurse("nurse-a");
    allocate(
        &store,
        &key,
        &a,
        Operation::Claim(Match::Matches),
        "2027-01-04T12:30:00+00:00[UTC]",
        Some(LAPSE),
    )
    .await
    .unwrap();
    allocate(
        &store,
        &key,
        &a,
        Operation::Release,
        "2027-01-04T13:00:00+00:00[UTC]",
        Some(LAPSE),
    )
    .await
    .unwrap();
    assert!(
        lapses(&store).await.is_empty(),
        "a release disarms the claim's lapse"
    );
    let b = nurse("nurse-b");
    allocate(
        &store,
        &key,
        &b,
        Operation::Claim(Match::Matches),
        "2027-01-04T14:00:00+00:00[UTC]",
        Some(LAPSE),
    )
    .await
    .unwrap();
    assert_eq!(vec!["18:00".to_owned()], lapses(&store).await);
    assert!(
        fire(&store, &key, "replica-a", "2027-01-04T16:30:00Z")
            .await
            .is_empty(),
        "the first claim's lapse never fires on the second"
    );
    assert_eq!(
        Some(party("nurse-b")),
        t1(&store, &key).await.0.owner.map(|o| *o)
    );
}

#[tokio::test]
async fn a_started_task_keeps_its_owner_when_the_lapse_fires() {
    if !admitted("a_started_task_keeps_its_owner_when_the_lapse_fires") {
        return;
    }
    let (store, key, _containers) = activated().await;
    allocate(
        &store,
        &key,
        &nurse("nurse-a"),
        Operation::Claim(Match::Matches),
        "2027-01-04T12:30:00+00:00[UTC]",
        Some(LAPSE),
    )
    .await
    .unwrap();
    crate::executor::move_task(&store, &key, "t1", "commence", "underway").await;
    assert_eq!(
        vec![LAPSE_KIND.to_owned()],
        fire(&store, &key, "replica-a", "2027-01-04T16:30:00Z").await
    );
    let (task, _, _) = t1(&store, &key).await;
    assert_eq!("underway", task.state.as_str());
    assert_eq!(
        Some(party("nurse-a")),
        task.owner.map(|o| *o),
        "a started task is never released by the engine"
    );
}

#[tokio::test]
async fn without_a_claim_time_a_claim_arms_nothing() {
    if !admitted("without_a_claim_time_a_claim_arms_nothing") {
        return;
    }
    let (store, key, _containers) = activated().await;
    allocate(
        &store,
        &key,
        &nurse("nurse-a"),
        Operation::Claim(Match::Matches),
        "2027-01-04T12:30:00+00:00[UTC]",
        None,
    )
    .await
    .unwrap();
    assert_eq!(Vec::<String>::new(), lapses(&store).await);
}

#[tokio::test]
async fn a_refused_claim_and_a_stale_version_store_nothing() {
    if !admitted("a_refused_claim_and_a_stale_version_store_nothing") {
        return;
    }
    let (store, key, _containers) = activated().await;
    let refused = allocate(
        &store,
        &key,
        &nurse("nurse-a"),
        Operation::Claim(Match::DoesNotMatch),
        "2027-01-04T12:30:00+00:00[UTC]",
        Some(LAPSE),
    )
    .await;
    assert!(
        matches!(refused, Err(AllocationError::Refused(_))),
        "{refused:?}"
    );
    let (_, row_version, uid) = t1(&store, &key).await;
    let now = at("2027-01-04T12:30:00+00:00[UTC]");
    let stale = allocation::apply(
        store.pool(),
        uid,
        row_version + 1,
        recording(&key),
        Request {
            caller: &nurse("nurse-a"),
            now: &now,
            lapse_after: Some(LAPSE),
        },
        |_, _| Operation::Claim(Match::Matches),
    )
    .await;
    assert!(
        matches!(stale, Err(AllocationError::Conflict { .. })),
        "{stale:?}"
    );
    assert_eq!(Vec::<String>::new(), lapses(&store).await);
    assert_eq!(None, t1(&store, &key).await.0.owner);
}
