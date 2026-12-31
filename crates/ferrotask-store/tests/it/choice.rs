// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Choice groups and their proposals at run time over the store (PROC
//! 2.0.0 draft, `CHOICE_GROUP`, "Aggregate state", "Engine moves,
//! confirmation and the never-list" and "Task operations").

use ferrotask_engine::group::choice::OverrideRefusal;
use ferrotask_engine::history::Pending;
use ferrotask_engine::moves::proposal::{Decider, ProposalRefusal};
use ferrotask_engine::phase::Supplied;
use ferrotask_store::choice::{self, Choosing, Deciding};
use ferrotask_store::execution;
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::moves;
use ferrotask_store::scope::{self, ScopeError};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_kind::ProposalKind;
use openehr_proc::draft::proc_2_0::execution::proposal_state::ProposalState;
use serde_json::json;
use uuid::Uuid;

use crate::executor::timers::task_uuid;
use crate::executor::{
    EXECUTION, activate, create_with, group, nurse, recording, task, tasks, work_plan,
};
use crate::support::{admitted, login_as, migrated};

fn now() -> jiff::ZonedDateTime {
    "2027-01-04T12:00:00Z[UTC]".parse().unwrap()
}

fn volume(value: i64) -> Supplied {
    Supplied {
        name: "target_volume".to_owned(),
        r#type: "Integer".to_owned(),
        value: json!(value),
    }
}

/// A plan whose body holds one choice group `pick` of `kind`, with
/// `override` and `confirmation`, between a `big` branch guarded by
/// `target_volume > 100` (none for a performer choice) and a `small`
/// default, each with one task.
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn choosing(kind: &str, overriding: &str, confirmation: &str, patient: bool) -> WorkPlan {
    let guarded = kind == "condition";
    let mut big = json!({
        "_type": "CHOICE_BRANCH",
        "id": "big",
        "is_default": false,
        "body": task("big_task")
    });
    if guarded {
        big["condition"] = json!({
            "_type": "CONTEXT_EXPRESSION",
            "expression": "target_volume > 100",
            "type": "Boolean"
        });
    }
    let small = json!({
        "_type": "CHOICE_BRANCH",
        "id": "small",
        "is_default": guarded,
        "body": task("small_task")
    });
    let pick = json!({
        "_type": "CHOICE_GROUP",
        "id": "pick",
        "archetype_node_id": "id5",
        "name": {"_type": "DV_TEXT", "value": "pick"},
        "required": true,
        "choice_kind": kind,
        "branches": [big, small],
        "override": overriding,
        "confirmation": confirmation
    });
    let plan = work_plan(&group("body", "sequential", &[pick]));
    let mut value = serde_json::to_value(&plan).unwrap();
    value["context"][0]["patient_derived"] = json!(patient);
    serde_json::from_value(value).unwrap()
}

async fn start(store: &Store, plan: &WorkPlan, key: &SubjectKey, volume_ml: i64) {
    create_with(store, plan, key, &[volume(volume_ml)])
        .await
        .unwrap();
    activate(store, plan, key).await.unwrap();
}

/// The choice group execution `pick`, its state and chosen branch.
async fn pick(store: &Store, key: &SubjectKey) -> (Uuid, String, Option<String>) {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::GroupExecution(group) if group.item_id == "pick" => Some((
                execution::uuid(&group.uid).unwrap(),
                group.state.as_str().to_owned(),
                group.chosen_branch,
            )),
            _ => None,
        })
        .unwrap()
}

async fn scope_version(store: &Store, group: Uuid) -> i64 {
    let mut conn = store.pool().acquire().await.unwrap();
    scope::live_of(&mut conn, EXECUTION, group)
        .await
        .unwrap()
        .unwrap()
        .row_version
}

fn items(tasks: &[(String, i32, String, bool)]) -> Vec<(String, String)> {
    tasks
        .iter()
        .map(|(item, _, state, _)| (item.clone(), state.clone()))
        .collect()
}

#[tokio::test]
async fn a_choice_on_workflow_data_takes_effect_and_reaches_its_body_alone() {
    if !admitted("a_choice_on_workflow_data_takes_effect_and_reaches_its_body_alone") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = choosing("condition", "prohibited", "required", false);
    start(&store, &plan, &key, 500).await;
    assert_eq!(Some("big".to_owned()), pick(&store, &key).await.2);
    assert_eq!(
        vec![("big_task".to_owned(), "available".to_owned())],
        items(&tasks(&store, &key).await),
        "the chosen body alone is reached"
    );
}

#[tokio::test]
async fn a_choice_on_patient_data_is_proposed_and_applied_once_confirmed() {
    if !admitted("a_choice_on_patient_data_is_proposed_and_applied_once_confirmed") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = choosing("condition", "prohibited", "required", true);
    start(&store, &plan, &key, 500).await;
    assert_eq!(None, pick(&store, &key).await.2, "nothing is chosen yet");
    assert_eq!(
        Vec::<(String, String)>::new(),
        items(&tasks(&store, &key).await)
    );
    let proposal: String = sqlx::query_scalar(
        "SELECT proposal_id FROM proposal WHERE execution_id = $1 AND proposal_state = 'pending'",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    let actor = nurse().actor;
    let now = now();
    let deciding = |decider| Deciding {
        proposal: &proposal,
        decider,
        actor: &actor,
        reason: None,
        now: &now,
    };
    assert!(
        matches!(
            choice::confirm(
                store.pool(),
                &FixtureCdr::default(),
                deciding(Decider::Unentitled),
                recording(&key)
            )
            .await,
            Err(ExecutorError::Proposal(ProposalRefusal::NotEntitled))
        ),
        "a person who may not decide is refused (rule W5)"
    );
    choice::confirm(
        store.pool(),
        &FixtureCdr::default(),
        deciding(Decider::Performer),
        recording(&key),
    )
    .await
    .unwrap();
    assert_eq!(Some("big".to_owned()), pick(&store, &key).await.2);
    assert_eq!(
        vec![("big_task".to_owned(), "available".to_owned())],
        items(&tasks(&store, &key).await)
    );
    assert!(
        matches!(
            choice::confirm(
                store.pool(),
                &FixtureCdr::default(),
                deciding(Decider::Performer),
                recording(&key)
            )
            .await,
            Err(ExecutorError::Proposal(ProposalRefusal::NotPending(_)))
        ),
        "a decided proposal is decided once (rule W5)"
    );
}

#[tokio::test]
async fn a_rejected_choice_leaves_the_group_and_is_not_proposed_again_unchanged() {
    if !admitted("a_rejected_choice_leaves_the_group_and_is_not_proposed_again_unchanged") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = choosing("condition", "prohibited", "required", true);
    start(&store, &plan, &key, 500).await;
    let proposal: String = sqlx::query_scalar(
        "SELECT proposal_id FROM proposal WHERE execution_id = $1 AND proposal_state = 'pending'",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    let (actor, now) = (nurse().actor, now());
    choice::reject(
        store.pool(),
        &FixtureCdr::default(),
        Deciding {
            proposal: &proposal,
            decider: Decider::Performer,
            actor: &actor,
            reason: None,
            now: &now,
        },
        recording(&key),
    )
    .await
    .unwrap();
    assert_eq!(
        None,
        pick(&store, &key).await.2,
        "a rejection leaves the group"
    );
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM proposal WHERE execution_id = $1 AND proposal_state = 'pending'",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        0, pending,
        "the same move on an unchanged basis is not proposed again"
    );
}

async fn choose(
    store: &Store,
    key: &SubjectKey,
    branch: &str,
    scope_version: i64,
) -> Result<(), ExecutorError> {
    let (actor, now) = (nurse().actor, now());
    let group = pick(store, key).await.0;
    choice::choose_branch(
        store.pool(),
        &FixtureCdr::default(),
        Choosing {
            group,
            scope_version,
            branch,
            reason: None,
            actor: &actor,
            now: &now,
        },
        recording(key),
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn a_performer_chooses_a_waiting_choice_under_its_scope_version() {
    if !admitted("a_performer_chooses_a_waiting_choice_under_its_scope_version") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = choosing("performer", "prohibited", "none", false);
    start(&store, &plan, &key, 500).await;
    let (group, state, chosen) = pick(&store, &key).await;
    assert_eq!(("available".to_owned(), None), (state, chosen));
    let read = scope_version(&store, group).await;
    assert!(
        matches!(
            choose(&store, &key, "small", read + 1).await,
            Err(ExecutorError::Scope(ScopeError::Conflict { .. }))
        ),
        "a stale scope version is refused"
    );
    choose(&store, &key, "small", read).await.unwrap();
    assert_eq!(Some("small".to_owned()), pick(&store, &key).await.2);
    assert_eq!(
        vec![("small_task".to_owned(), "available".to_owned())],
        items(&tasks(&store, &key).await)
    );
    let read = scope_version(&store, group).await;
    assert!(
        matches!(
            choose(&store, &key, "big", read).await,
            Err(ExecutorError::Override(OverrideRefusal::Prohibited))
        ),
        "an override prohibited forbids is refused"
    );
}

#[tokio::test]
async fn an_allowed_override_before_the_body_starts_replaces_the_reached_body() {
    if !admitted("an_allowed_override_before_the_body_starts_replaces_the_reached_body") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = choosing("condition", "allowed", "none", false);
    start(&store, &plan, &key, 500).await;
    let group = pick(&store, &key).await.0;
    let read = scope_version(&store, group).await;
    choose(&store, &key, "small", read).await.unwrap();
    assert_eq!(Some("small".to_owned()), pick(&store, &key).await.2);
    assert_eq!(
        vec![
            ("big_task".to_owned(), "cancelled".to_owned()),
            ("small_task".to_owned(), "available".to_owned())
        ],
        items(&tasks(&store, &key).await),
        "the overridden body is cancelled and the chosen one reached"
    );
}

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
async fn a_rejected_data_absent_proposal_ends_its_task_with_its_times_and_the_group_aggregates() {
    const CASE: &str =
        "a_rejected_data_absent_proposal_ends_its_task_with_its_times_and_the_group_aggregates";
    if !admitted(CASE) {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = work_plan(&group("body", "sequential", &[task("only")]));
    start(&store, &plan, &key, 500).await;
    let target = task_uuid(&store, &key, "only", 1).await;
    let uid = "6a0d2c4e-1b3f-4d5a-9e7c-8f1a2b3c4d5e";
    let id = |value: String| -> HierObjectId {
        serde_json::from_value(json!({"_type": "HIER_OBJECT_ID", "value": value})).unwrap()
    };
    let absent = Proposal {
        uid: id(uid.to_owned()),
        work_plan_execution: id(EXECUTION.to_string()),
        target: id(target.to_string()),
        kind: ProposalKind::DataAbsent,
        source: "absence/start".to_owned(),
        transition: None,
        branch_id: None,
        priority: None,
        arguments: None,
        basis: None,
        results: None,
        state: ProposalState::Pending,
        created_time: Iso8601DateTime {
            value: "2027-01-04T11:00:00Z".to_owned(),
        },
        decided_time: None,
        decided_by: None,
    };
    let made = Pending::new(crate::events::event(
        "RECORD_EVENT",
        0,
        &json!({
            "target": {"_type": "HIER_OBJECT_ID", "value": uid},
            "change": serde_json::to_value(&absent).unwrap()
        }),
    ))
    .unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    moves::propose(&mut tx, EXECUTION, &absent, recording(&key), vec![made])
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let (actor, now) = (nurse().actor, now());
    choice::reject(
        store.pool(),
        &FixtureCdr::default(),
        Deciding {
            proposal: uid,
            decider: Decider::Performer,
            actor: &actor,
            reason: None,
            now: &now,
        },
        recording(&key),
    )
    .await
    .expect("the rejection ends the required task and its group aggregates");
    let mut conn = store.pool().acquire().await.unwrap();
    let items = execution::items(&mut conn, EXECUTION, Some(&key))
        .await
        .unwrap();
    let ended = items
        .iter()
        .find_map(|stored| match &stored.record {
            ItemExecution::TaskExecution(task) if task.item_id == "only" => Some(task.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!("abandoned", ended.state.as_str());
    assert_eq!(
        Some("2027-01-04T12:00:00+00:00".to_owned()),
        ended.end_time.map(|time| time.value),
        "the abandoned task keeps the time it ended"
    );
    let body = items
        .iter()
        .find_map(|stored| match &stored.record {
            ItemExecution::GroupExecution(group) if group.item_id == "body" => Some(group.clone()),
            _ => None,
        })
        .unwrap();
    assert_ne!(
        "available",
        body.state.as_str(),
        "the group took its aggregate state"
    );
}
