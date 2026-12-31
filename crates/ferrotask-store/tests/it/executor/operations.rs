// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution operations over the store: cancel, abandon, replace and
//! update an execution, and the timeline origin activation evaluates
//! (PROC 2.0.0 draft, "Execution operations").

use ferrotask_engine::execution::{Act, Concept, Ending, Loaded};
use ferrotask_engine::phase::Supplied;
use ferrotask_store::execution;
use ferrotask_store::executor::ending::Replacing;
use ferrotask_store::executor::{self, ExecutorError, Updating};
use ferrotask_store::history::{self};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use serde_json::json;

use crate::support::{admitted, login_as, migrated, run};

use super::timers::{armed, armed_scope};
use super::{
    EXECUTION, activate, at, create, create_with, kinds, move_task, nurse, people, read_plan,
    recording, sequential, tasks, volume,
};

#[tokio::test]
async fn cancel_execution_ends_its_tasks_and_leaves_every_open_scope() {
    if !admitted("cancel_execution_ends_its_tasks_and_leaves_every_open_scope") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    armed_scope(&store).await;
    // NOTE: docs/architecture.md section 7.5: a scope per record: the work plan, its plan,
    // the plan's body group and the first task the sequential group reaches.
    assert_eq!((4, 1), armed(&owner).await);
    let (caller, at) = (nurse(), at());
    executor::ending::end(
        store.pool(),
        EXECUTION,
        &Ending::Cancel,
        &people,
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
        ExecutionStatus::Cancelled,
        read_plan(&store, &key).await.record.status
    );
    assert_eq!(
        vec![("a".to_owned(), 1, "cancelled".to_owned(), false)],
        tasks(&store, &key).await,
        "a task nobody started is cancelled"
    );
    assert_eq!(
        (0, 0),
        armed(&owner).await,
        "every open scope is left and its timer disarmed"
    );
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
async fn abandon_execution_holds_a_persons_started_task() {
    if !admitted("abandon_execution_holds_a_persons_started_task") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    move_task(&store, &key, "a", "commence", "underway").await;
    armed_scope(&store).await;
    let (caller, at) = (nurse(), at());
    executor::ending::end(
        store.pool(),
        EXECUTION,
        &Ending::Abandon,
        &people,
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
        ExecutionStatus::Abandoned,
        read_plan(&store, &key).await.record.status
    );
    assert_eq!(
        vec![("a".to_owned(), 1, "underway".to_owned(), false)],
        tasks(&store, &key).await,
        "a person's started task stays underway under its hold"
    );
    let holds: Vec<(String, String)> =
        sqlx::query_as("SELECT hold_state, record ->> 'outcome' FROM hold WHERE execution_id = $1")
            .bind(EXECUTION)
            .fetch_all(owner.pool())
            .await
            .unwrap();
    assert_eq!(vec![("open".to_owned(), "abandon".to_owned())], holds);
    assert_eq!((0, 0), armed(&owner).await);
    assert!(
        matches!(
            executor::ending::end(
                store.pool(),
                EXECUTION,
                &Ending::Cancel,
                &people,
                Act {
                    caller: &caller,
                    at: &at,
                    reason: None,
                },
                recording(&key),
            )
            .await,
            Err(ExecutorError::End(_))
        ),
        "an ended execution is not ended again"
    );
}

/// The content hash of the definition's newer version.

#[tokio::test]
async fn replace_execution_abandons_the_old_execution_for_one_on_the_newer_version() {
    if !admitted("replace_execution_abandons_the_old_execution_for_one_on_the_newer_version") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    run(
        &store,
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256('\\x7b7d'), 'tp', 'plan', '1.1.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
         INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
         VALUES (sha256('\\x7b7d'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])"
            .to_owned(),
    )
    .await
    .unwrap();
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    move_task(&store, &key, "a", "commence", "underway").await;
    armed_scope(&store).await;
    let newer: DefinitionId = serde_json::from_value(json!({
        "_type": "DEFINITION_ID",
        "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.1.0"
    }))
    .unwrap();
    let definition = WorkPlan {
        definition_id: newer.clone(),
        ..sequential()
    };
    let (caller, at) = (nurse(), at());
    let new = executor::ending::replace(
        store.pool(),
        Replacing {
            execution: EXECUTION,
            definition: &definition,
            parameters: &[volume()],
            artefact: &crate::support::EMPTY_OBJECT,
            loaded: Loaded::Usable,
            concept: Concept::Same,
            manifest: None,
            modules: None,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
            deployed: &crate::records::deployed(&store, &crate::support::EMPTY_OBJECT).await,
        },
        &people,
        recording(&key),
    )
    .await
    .unwrap();

    let old = read_plan(&store, &key).await.record;
    assert_eq!(ExecutionStatus::Abandoned, old.status);
    assert_eq!(Some(HierObjectId::from(new)), old.replaced_by);
    let mut conn = store.pool().acquire().await.unwrap();
    let replacement = execution::work_plan(&mut conn, new, Some(&key))
        .await
        .unwrap()
        .record;
    assert_eq!(ExecutionStatus::Planned, replacement.status);
    assert_eq!(Some(HierObjectId::from(EXECUTION)), replacement.replaces);
    assert_eq!(newer, replacement.definition);
    assert_eq!(
        vec![(volume().name, Some(Box::new(volume().value)))],
        execution::values(&mut conn, new, Some(&key))
            .await
            .unwrap()
            .into_iter()
            .map(|value| (value.variable, value.value))
            .collect::<Vec<_>>(),
        "the new execution starts with the parameter value supplied"
    );
    let holds: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM hold WHERE execution_id = $1 AND hold_state = 'open'",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        1, holds,
        "the underway task is offered back to its performer"
    );
    assert_eq!((0, 0), armed(&owner).await);
    for id in [EXECUTION, new] {
        history::verify(store.pool(), id).await.unwrap();
    }
}

#[tokio::test]
async fn update_execution_changes_a_planned_execution_and_is_refused_once_active() {
    if !admitted("update_execution_changes_a_planned_execution_and_is_refused_once_active") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    let (caller, at) = (nurse(), at());
    let origin = Iso8601DateTime {
        value: "2027-01-05T08:00:00Z".to_owned(),
    };
    let parameters = [Supplied {
        name: "target_volume".to_owned(),
        r#type: "Integer".to_owned(),
        value: json!(750),
    }];
    let updating = |timeline_origin: Iso8601DateTime| Updating {
        execution: EXECUTION,
        definition: &plan,
        parameters: &parameters,
        based_on: None,
        encounter: None,
        timeline_origin: Some(timeline_origin),
        act: Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
    };
    executor::update(store.pool(), updating(origin.clone()), recording(&key))
        .await
        .unwrap();
    assert_eq!(
        vec![
            "RECORD_EVENT WORK_PLAN_EXECUTION",
            "RECORD_EVENT CONTEXT_VALUE",
            "RECORD_EVENT CONTEXT_VALUE",
            "RECORD_EVENT WORK_PLAN_EXECUTION"
        ],
        kinds(&store, &key).await,
        "the parameter as a change of its CONTEXT_VALUE, the origin in one change of the execution (rule E28)"
    );
    assert_eq!(
        Some(Box::new(origin.clone())),
        read_plan(&store, &key).await.record.timeline_origin
    );
    let values = {
        let mut conn = store.pool().acquire().await.unwrap();
        execution::values(&mut conn, EXECUTION, Some(&key))
            .await
            .unwrap()
    };
    assert_eq!(Some(&json!(750)), values[0].value.as_deref());

    activate(&store, &plan, &key).await.unwrap();
    assert_eq!(
        Some(Box::new(origin.clone())),
        read_plan(&store, &key).await.record.timeline_origin,
        "activation keeps the origin set before it"
    );
    let before = kinds(&store, &key).await.len();
    let later = Iso8601DateTime {
        value: "2027-01-06T08:00:00Z".to_owned(),
    };
    assert!(matches!(
        executor::update(store.pool(), updating(later), recording(&key)).await,
        Err(ExecutorError::Update(_))
    ));
    assert_eq!(
        before,
        kinds(&store, &key).await.len(),
        "a refused update records nothing"
    );
    assert_eq!(
        Some(Box::new(origin)),
        read_plan(&store, &key).await.record.timeline_origin
    );
}

#[tokio::test]
async fn activation_evaluates_the_definitions_timeline_origin() {
    if !admitted("activation_evaluates_the_definitions_timeline_origin") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let mut plan = serde_json::to_value(sequential()).unwrap();
    plan["context"].as_array_mut().unwrap().push(json!({
        "_type": "PARAMETER_VARIABLE",
        "name": "surgery",
        "type": "Iso8601_date_time",
        "patient_derived": false,
        "is_mandatory": true
    }));
    plan["timeline_origin"] = json!({
        "_type": "CONTEXT_EXPRESSION",
        "expression": "surgery",
        "type": "Iso8601_date_time"
    });
    let plan: WorkPlan = serde_json::from_value(plan).unwrap();
    let surgery = Supplied {
        name: "surgery".to_owned(),
        r#type: "Iso8601_date_time".to_owned(),
        value: json!({"_type": "Iso8601_date_time", "value": "2027-01-05T08:00:00Z"}),
    };
    create_with(&store, &plan, &key, &[volume(), surgery])
        .await
        .unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let record = read_plan(&store, &key).await.record;
    assert_eq!(
        Some("2027-01-05T09:00:00+01:00"),
        record
            .timeline_origin
            .as_deref()
            .map(|origin| origin.value.as_str()),
        "the definition's origin, in the execution's zone"
    );
    assert_ne!(record.activation_time, record.timeline_origin);
}
