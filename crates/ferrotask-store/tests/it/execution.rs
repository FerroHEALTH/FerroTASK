// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution records of the PROC 2.0.0 draft in the store: each its
//! own row, sealed under the patient's key when it names one, written only
//! with the events that record it (rule H1), and a terminal item execution
//! never moves again (rule E5).

use ferrotask_store::deployment::{Deployed, DeploymentId, Undeployed};
use ferrotask_store::execution::{self, Change, ExecutionError, Write};
use ferrotask_store::store::Store;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use uuid::Uuid;

use crate::events;
use crate::records::{
    self, created, item_created, pending, plan_created, plan_of, recording, seed, task, task_of,
};
use crate::support::{admitted, constraint, login_as, migrated, run};

const EXECUTION: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0e01);

/// The work plan execution as stored: its clear record and its sealed one.
async fn row(store: &Store, id: Uuid) -> (Option<String>, Option<Vec<u8>>, Option<Uuid>) {
    sqlx::query_as(
        "SELECT record::text, record_sealed, key_id FROM work_plan_execution WHERE execution_id = $1",
    )
    .bind(id)
    .fetch_one(store.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn an_individual_execution_is_sealed_and_opens_only_under_its_key() {
    if !admitted("an_individual_execution_is_sealed_and_opens_only_under_its_key") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&application).await;
    seed(&application, EXECUTION, Some(&key), "available").await;

    let (clear, sealed, key_id) = row(&owner, EXECUTION).await;
    assert_eq!(None, clear, "an individual's record is never in the clear");
    assert!(sealed.is_some());
    assert_eq!(Some(key.key_id()), key_id);
    assert!(
        !String::from_utf8_lossy(&sealed.unwrap()).contains(records::EHR),
        "the sealed record holds no EHR id in the clear"
    );

    let mut conn = application.pool().acquire().await.unwrap();
    let stored = execution::work_plan(&mut conn, EXECUTION, Some(&key))
        .await
        .unwrap();
    let mut expected = records::work_plan(EXECUTION, "active", true);
    let head: Uuid =
        sqlx::query_scalar("SELECT segment_id FROM history_segment WHERE instance_id = $1")
            .bind(EXECUTION)
            .fetch_one(owner.pool())
            .await
            .unwrap();
    expected.history_head = head.into();
    assert_eq!(
        expected, stored.record,
        "the history head is the open segment"
    );
    assert_eq!(1, stored.row_version);
    for other in [None, Some(&crate::support::subject_key(&application).await)] {
        assert!(
            matches!(
                execution::work_plan(&mut conn, EXECUTION, other).await,
                Err(ExecutionError::Unsealed)
            ),
            "no key, or another subject's, opens nothing"
        );
    }
    let plans = execution::plans(&mut conn, EXECUTION).await.unwrap();
    assert_eq!(
        vec![records::task_plan(plan_of(EXECUTION), EXECUTION, "active")],
        plans
            .into_iter()
            .map(|plan| plan.record)
            .collect::<Vec<_>>()
    );
    let items = execution::items(&mut conn, EXECUTION, None).await.unwrap();
    assert_eq!(
        vec![task(
            task_of(EXECUTION),
            plan_of(EXECUTION),
            "available",
            false
        )],
        items
            .into_iter()
            .map(|item| item.record)
            .collect::<Vec<_>>(),
        "a task with no patient focus is kept in the clear"
    );
}

#[tokio::test]
async fn a_group_execution_is_kept_in_the_clear() {
    if !admitted("a_group_execution_is_kept_in_the_clear") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    seed(&application, EXECUTION, None, "planned").await;
    let (clear, sealed, key_id) = row(&owner, EXECUTION).await;
    assert!(clear.is_some());
    assert_eq!((None, None), (sealed, key_id));
    let mut conn = application.pool().acquire().await.unwrap();
    let stored = execution::work_plan(&mut conn, EXECUTION, None)
        .await
        .unwrap();
    assert_eq!("group", stored.record.subject_kind.as_str());
}

#[tokio::test]
async fn an_item_execution_with_a_patient_focus_is_sealed() {
    if !admitted("an_item_execution_with_a_patient_focus_is_sealed") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&application).await;
    seed(&application, EXECUTION, Some(&key), "available").await;
    let focused = Uuid::from_u128(0x0e_f0);
    let mut item = task(focused, plan_of(EXECUTION), "planned", true);
    if let ItemExecution::TaskExecution(task) = &mut item {
        task.execution_number = 2;
    }
    let mut tx = application.pool().begin().await.unwrap();
    execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            items: vec![Write::New(&item)],
            ..Change::default()
        },
        pending([item_created(focused, plan_of(EXECUTION), "planned")]),
        recording(Some(&key)),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let (clear, key_id): (Option<String>, Option<Uuid>) = sqlx::query_as(
        "SELECT record::text, key_id FROM item_execution WHERE item_execution_id = $1",
    )
    .bind(focused)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!((None, Some(key.key_id())), (clear, key_id));
    let mut conn = application.pool().acquire().await.unwrap();
    assert!(matches!(
        execution::item(&mut conn, focused, None).await,
        Err(ExecutionError::Unsealed)
    ));
    assert_eq!(
        item,
        execution::item(&mut conn, focused, Some(&key))
            .await
            .unwrap()
            .record
    );
}

#[tokio::test]
async fn a_creation_whose_events_do_not_record_it_stores_nothing() {
    if !admitted("a_creation_whose_events_do_not_record_it_stores_nothing") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let definition = records::definition(&application).await;
    let deployment = records::deployed(&application, &definition).await;
    let refused = |events, record_status: &'static str| {
        let application = application.clone();
        let deployment = deployment.clone();
        async move {
            let mut tx = application.pool().begin().await.unwrap();
            execution::create(
                &mut tx,
                &definition,
                &records::work_plan(EXECUTION, record_status, false),
                pending(events),
                &deployment,
                recording(None),
            )
            .await
        }
    };
    assert!(matches!(
        refused(vec![events::context(0, "risk")], "planned").await,
        Err(ExecutionError::Mismatch)
    ));
    assert!(matches!(
        refused(vec![created(Uuid::from_u128(7), false)], "planned").await,
        Err(ExecutionError::Mismatch)
    ));
    assert!(matches!(
        refused(Vec::new(), "planned").await,
        Err(ExecutionError::Unrecorded)
    ));
    assert!(matches!(
        refused(vec![created(EXECUTION, false)], "active").await,
        Err(ExecutionError::NotPlanned(_))
    ));

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM work_plan_execution")
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert_eq!(0, count, "a refused creation stores nothing");
}

// NOTE: FerroHEALTH governance profile, "Deployments": a work plan execution starts only through the live, latest version of a deployment of its definition.
#[tokio::test]
async fn a_creation_through_no_live_deployment_of_its_definition_stores_nothing() {
    if !admitted("a_creation_through_no_live_deployment_of_its_definition_stores_nothing") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let definition = records::definition(&application).await;
    let other = records::definition_of(
        &application,
        &crate::executor::work_plan(&crate::executor::group(
            "body",
            "parallel",
            &[crate::executor::task("t2")],
        )),
    )
    .await;
    let refused = |deployment: Deployed| {
        let application = application.clone();
        async move {
            let mut tx = application.pool().begin().await.unwrap();
            execution::create(
                &mut tx,
                &definition,
                &records::work_plan(EXECUTION, "planned", false),
                pending(vec![created(EXECUTION, false)]),
                &deployment,
                recording(None),
            )
            .await
        }
    };
    let unknown = Deployed {
        deployment: DeploymentId::new(Uuid::from_u128(0x0d0d).to_string()),
        version: 1,
    };
    assert!(matches!(
        refused(unknown).await,
        Err(ExecutionError::NotDeployed(Undeployed::Unknown))
    ));
    let elsewhere = records::deployed(&application, &other).await;
    assert!(matches!(
        refused(elsewhere).await,
        Err(ExecutionError::NotDeployed(Undeployed::OtherDefinition))
    ));
    let changed = records::deployed(&owner, &definition).await;
    next_version(&owner, &changed, false).await;
    assert!(matches!(
        refused(changed).await,
        Err(ExecutionError::NotDeployed(Undeployed::Changed))
    ));
    let withdrawn = records::deployed(&owner, &definition).await;
    next_version(&owner, &withdrawn, true).await;
    assert!(matches!(
        refused(withdrawn).await,
        Err(ExecutionError::NotDeployed(Undeployed::Withdrawn))
    ));

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM work_plan_execution")
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert_eq!(0, count, "a refused creation stores nothing");
}

/// Writes version 2 of `deployment`, withdrawn when `withdrawn`.
async fn next_version(owner: &Store, deployment: &Deployed, withdrawn: bool) {
    sqlx::query(
        "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, withdrawn, journal_entry) \
         SELECT deployment_id, 2, artefact_hash, settings, set_by, $2, journal_entry \
         FROM deployment WHERE deployment_id = $1::uuid AND version = 1",
    )
    .bind(deployment.deployment.as_str())
    .bind(withdrawn)
    .execute(owner.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn a_write_that_does_not_fit_its_records_stores_nothing() {
    if !admitted("a_write_that_does_not_fit_its_records_stores_nothing") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    seed(&application, EXECUTION, None, "available").await;
    let other = Uuid::from_u128(0x0e_02);
    let mut tx = application.pool().begin().await.unwrap();
    let mut plan = records::task_plan(Uuid::from_u128(0x0e_03), EXECUTION, "active");
    plan.execution_number = 2;
    let missing = execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            plans: vec![Write::New(&plan)],
            ..Change::default()
        },
        pending([events::context(0, "risk")]),
        recording(None),
    )
    .await;
    assert!(
        matches!(missing, Err(ExecutionError::Mismatch)),
        "a new plan execution has its creation event: {missing:?}"
    );
    tx.rollback().await.unwrap();

    let mut tx = application.pool().begin().await.unwrap();
    let foreign = records::task_plan(Uuid::from_u128(0x0e_04), other, "active");
    let elsewhere = execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            plans: vec![Write::New(&foreign)],
            ..Change::default()
        },
        pending([plan_created(Uuid::from_u128(0x0e_04), other, "active")]),
        recording(None),
    )
    .await;
    assert!(matches!(elsewhere, Err(ExecutionError::Foreign)));
    tx.rollback().await.unwrap();

    let mut tx = application.pool().begin().await.unwrap();
    let moved = task(task_of(EXECUTION), plan_of(EXECUTION), "underway", false);
    let stale = execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            items: vec![Write::Changed {
                record: &moved,
                row_version: 3,
            }],
            ..Change::default()
        },
        pending([events::moved(0, task_of(EXECUTION), "commence", "underway")]),
        recording(None),
    )
    .await;
    assert!(matches!(stale, Err(ExecutionError::Conflict)));
    tx.rollback().await.unwrap();

    let counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM task_plan_execution), \
                (SELECT count(*) FROM history WHERE instance_id = $1)",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!((1, 4), counts, "only the seed is stored");
}

#[tokio::test]
async fn a_terminal_item_execution_never_moves_but_into_entered_in_error() {
    if !admitted("a_terminal_item_execution_never_moves_but_into_entered_in_error") {
        return;
    }
    let (_postgres, owner) = migrated().await;
    seed(&owner, EXECUTION, None, "completed").await;
    let task = task_of(EXECUTION);
    let error = run(
        &owner,
        format!("UPDATE item_execution SET state = 'available' WHERE item_execution_id = '{task}'"),
    )
    .await
    .unwrap_err();
    assert_eq!("item_execution_keeps_place", constraint(&error));
    let error = run(
        &owner,
        format!("UPDATE item_execution SET item_id = 't2' WHERE item_execution_id = '{task}'"),
    )
    .await
    .unwrap_err();
    assert_eq!("item_execution_keeps_place", constraint(&error));
    run(
        &owner,
        format!(
            "UPDATE item_execution SET state = 'entered_in_error' WHERE item_execution_id = '{task}'"
        ),
    )
    .await
    .unwrap();
    let error = run(
        &owner,
        format!("UPDATE item_execution SET state = 'completed' WHERE item_execution_id = '{task}'"),
    )
    .await
    .unwrap_err();
    assert_eq!("item_execution_keeps_place", constraint(&error));
    let mut conn = owner.pool().acquire().await.unwrap();
    assert!(
        matches!(
            execution::item(&mut conn, task, None).await,
            Err(ExecutionError::Inconsistent)
        ),
        "a column moved beside its record is read as inconsistent"
    );
}
