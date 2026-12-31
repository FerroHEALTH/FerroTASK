// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Creation, activation and termination with their records and events,
//! their refusals, and repeats reached one iteration at a time.

use super::{
    EXECUTION, activate, at, complete_the_plan, create, create_with, group, items, kinds, nurse,
    read_plan, recording, repeated, sequential, task, volume, work_plan,
};
use crate::journal_sink::{UNREAD, application};
use crate::records::{self};
use crate::support::{admitted, login_as, migrated};
use ferrotask_engine::execution::Act;
use ferrotask_engine::phase::termination::HandOffs;
use ferrotask_engine::phase::{ActivateError, CreateError, Supplied};
use ferrotask_store::execution::{self};
use ferrotask_store::executor::{self, ExecutorError};
use ferrotask_store::halt::{self, Scope};
use ferrotask_store::history::{self};
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use serde_json::{Value, json};

#[tokio::test]
async fn activation_at_another_row_version_is_refused_and_changes_nothing() {
    if !admitted("activation_at_another_row_version_is_refused_and_changes_nothing") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    let before = read_plan(&store, &key).await;
    let (caller, at) = (nurse(), at());
    let stale = before.row_version.checked_add(1).unwrap();
    let refused = executor::activate(
        store.pool(),
        &FixtureCdr::default(),
        EXECUTION,
        Some(stale),
        &plan,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(&key),
    )
    .await;
    assert!(
        matches!(refused, Err(ExecutorError::Conflict { expected }) if expected == stale),
        "{refused:?}"
    );
    let after = read_plan(&store, &key).await;
    assert_eq!(ExecutionStatus::Planned, after.record.status);
    assert_eq!(before.row_version, after.row_version);
    executor::activate(
        store.pool(),
        &FixtureCdr::default(),
        EXECUTION,
        Some(before.row_version),
        &plan,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(&key),
    )
    .await
    .unwrap();
    assert_eq!(
        ExecutionStatus::Active,
        read_plan(&store, &key).await.record.status
    );
}

#[tokio::test]
async fn create_activate_and_terminate_each_store_their_records_and_events() {
    if !admitted("create_activate_and_terminate_each_store_their_records_and_events") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();

    create(&store, &plan, &key).await.unwrap();
    assert_eq!(
        vec![
            "RECORD_EVENT WORK_PLAN_EXECUTION",
            "RECORD_EVENT CONTEXT_VALUE"
        ],
        kinds(&store, &key).await
    );
    let values = {
        let mut conn = store.pool().acquire().await.unwrap();
        execution::values(&mut conn, EXECUTION, Some(&key))
            .await
            .unwrap()
    };
    assert_eq!(1, values.len());
    assert_eq!(Some(&json!(500)), values[0].value.as_deref());
    let stored = read_plan(&store, &key).await;
    assert_eq!(ExecutionStatus::Planned, stored.record.status);
    assert_eq!(
        (None, None),
        (stored.record.manifest, stored.record.modules),
        "the execution names what it resolved and copies nothing (rule E1)"
    );
    assert!(
        items(&store, &key).await.is_empty(),
        "nothing is reached before activation"
    );

    activate(&store, &plan, &key).await.unwrap();
    assert_eq!(
        vec![
            ("a".to_owned(), None, false),
            ("body".to_owned(), None, false)
        ],
        items(&store, &key).await,
        "a sequential group of three holds one task execution after activation (rule E2)"
    );
    let stored = read_plan(&store, &key).await;
    assert_eq!(ExecutionStatus::Active, stored.record.status);
    assert!(stored.record.activation_time.is_some());
    assert!(matches!(
        activate(&store, &plan, &key).await,
        Err(ExecutorError::Activate(ActivateError::NotPlanned(_)))
    ));

    let at = at();
    assert_eq!(
        None,
        executor::terminate(
            store.pool(),
            EXECUTION,
            HandOffs::Closed,
            &at,
            recording(&key)
        )
        .await
        .unwrap(),
        "an execution with an open plan runs on"
    );
    complete_the_plan(&store, &key).await;
    assert_eq!(
        Some(ExecutionStatus::Completed),
        executor::terminate(
            store.pool(),
            EXECUTION,
            HandOffs::Closed,
            &at,
            recording(&key)
        )
        .await
        .unwrap()
    );
    let stored = read_plan(&store, &key).await;
    assert_eq!(ExecutionStatus::Completed, stored.record.status);
    assert!(stored.record.termination_time.is_some());
    let ended: bool = sqlx::query_scalar(
        "SELECT ends_execution FROM history_segment WHERE instance_id = $1 AND last_seq IS NOT NULL",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert!(ended, "the termination closes the history's segment");
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
async fn a_repeat_is_reached_one_iteration_at_a_time() {
    if !admitted("a_repeat_is_reached_one_iteration_at_a_time") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = work_plan(&group("body", "parallel", &[repeated(task("obs"))]));
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    assert_eq!(
        vec![
            ("body".to_owned(), None, false),
            ("obs".to_owned(), Some(1), false)
        ],
        items(&store, &key).await,
        "a 90-day four-times-daily repeat holds its first iteration only (rule E2)"
    );
}

#[tokio::test]
async fn a_parallel_repeat_is_stored_with_every_instance_and_its_bound_element() {
    if !admitted("a_parallel_repeat_is_stored_with_every_instance_and_its_bound_element") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let mut obs = task("obs");
    obs["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "parallel": true,
        "instances": {"_type": "CONTEXT_EXPRESSION", "expression": "sites", "type": "List<String>"},
        "instance_variable": "site",
        "instance_is_focus": false
    });
    let mut definition =
        serde_json::to_value(work_plan(&group("body", "parallel", &[obs]))).unwrap();
    let context = definition["context"].as_array_mut().unwrap();
    context.push(
        json!({"_type": "PARAMETER_VARIABLE", "name": "sites", "type": "List<String>",
        "patient_derived": false, "is_mandatory": true}),
    );
    context.push(
        json!({"_type": "LOCAL_VARIABLE", "name": "site", "type": "String",
        "patient_derived": false}),
    );
    let plan: WorkPlan = serde_json::from_value(definition).unwrap();
    let sites = Supplied {
        name: "sites".to_owned(),
        r#type: "List<String>".to_owned(),
        value: json!(["left arm", "right arm", "left leg"]),
    };
    create_with(&store, &plan, &key, &[volume(), sites])
        .await
        .unwrap();
    activate(&store, &plan, &key).await.unwrap();
    assert_eq!(
        vec![
            ("body".to_owned(), None, false),
            ("obs".to_owned(), Some(1), false),
            ("obs".to_owned(), Some(2), false),
            ("obs".to_owned(), Some(3), false)
        ],
        items(&store, &key).await,
        "a parallel repeat creates every instance when reached (rule E14)"
    );
    let mut conn = store.pool().acquire().await.unwrap();
    let mut bound: Vec<Value> = execution::values(&mut conn, EXECUTION, Some(&key))
        .await
        .unwrap()
        .into_iter()
        .filter(|value| value.variable == "site")
        .map(|value| {
            assert!(value.scope.is_some(), "an instance's value is scoped to it");
            *value.value.unwrap()
        })
        .collect();
    bound.sort_by_key(ToString::to_string);
    assert_eq!(
        vec![json!("left arm"), json!("left leg"), json!("right arm")],
        bound
    );
}

#[tokio::test]
async fn a_halted_definition_is_neither_created_nor_activated() {
    if !admitted("a_halted_definition_is_neither_created_nor_activated") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    halt::set(
        &mut tx,
        application(),
        UNREAD,
        halt::Change {
            scope: Scope::Artefact(records::definition(&store).await),
            halted: true,
            set_by: "approver-1",
            reason: "recall",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    assert!(matches!(
        activate(&store, &plan, &key).await,
        Err(ExecutorError::Activate(ActivateError::Halted(_)))
    ));
    let refused = create(&store, &plan, &key).await;
    assert!(
        matches!(refused, Err(ExecutorError::Create(CreateError::Halted(_)))),
        "{refused:?}"
    );
    let mut conn = store.pool().acquire().await.unwrap();
    assert_eq!(
        ExecutionStatus::Planned,
        execution::work_plan(&mut conn, EXECUTION, Some(&key))
            .await
            .unwrap()
            .record
            .status,
        "a refused activation leaves the execution planned"
    );
}
