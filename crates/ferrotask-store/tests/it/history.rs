// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A task transition is one transaction applied once, and the history it
//! appends is a hash chain that detects a removed or altered row.

use std::collections::BTreeMap;

use ferrotask_store::chain::ChainError;
use ferrotask_store::history::{self, ArtefactKind, Body, Event, HistoryError, Record};
use ferrotask_store::store::Store;
use ferrotask_store::transition::{self, Step, TaskKey, TransitionError};
use openehr_base::v1_2::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::v1_7::task_planning::definition::task_lifecycle::TaskLifecycle;
use openehr_proc::v1_7::task_planning::history::task_event_record::TaskEventRecord;
use openehr_proc::v1_7::task_planning::history::task_plan_event_record::TaskPlanEventRecord;
use uuid::Uuid;

use crate::support::{admitted, login_as, migrated, run};

const INSTANCE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00c1);

/// An instance of a TP artefact with one available task, `/t1`.
async fn instance(owner: &Store) {
    run(
        owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode(repeat('aa', 32), 'hex'), 'tp', 'plan', '1.0.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO plan_instance (instance_id, artefact_hash, key_id, ehr_id_sealed, seal_algorithm, plan_state, materialised) \
             VALUES ('{INSTANCE}', decode(repeat('aa', 32), 'hex'), gen_random_uuid(), decode(repeat('cc', 40), 'hex'), 'aes-256-gcm', 'active', '{{}}'); \
             INSERT INTO task_state (instance_id, task_path, lifecycle_state) VALUES ('{INSTANCE}', '/t1', 'available')"
        ),
    )
    .await
    .unwrap();
}

fn task_event(state: TaskLifecycle, reason: &str) -> TaskEventRecord {
    TaskEventRecord {
        time: Iso8601DateTime {
            value: "2026-12-10T09:30:00Z".to_owned(),
        },
        description: None,
        task_id: "/t1".to_owned(),
        lifecycle_state: state,
        notifications_sent: None,
        entry_instances: None,
        preconditions_satisfied: true,
        wait_conditions_satisfied: false,
        lifecycle_transition_reason: Some(reason.to_owned()),
    }
}

fn record(event: &Event) -> Record {
    Record {
        event_kind: event.kind().to_owned(),
        artefact_kind: ArtefactKind::Tp,
        data_category: "default".to_owned(),
        retain_until_micros: 1_900_000_000_000_000,
        body: Body::Clear(event.encode().unwrap()),
    }
}

fn step(state: TaskLifecycle, name: &str) -> Step {
    Step {
        lifecycle_state: name.to_owned(),
        record: record(&Event::Task(task_event(state, name))),
    }
}

/// Returns once `count` application sessions wait on a row lock, as the
/// database reports it; no clock is read.
async fn waiting_on_the_row(owner: &Store, count: i64) {
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE usename = 'ferrotask_application_login' AND wait_event_type = 'Lock'",
        )
        .fetch_one(owner.pool())
        .await
        .unwrap();
        if waiting == count {
            return;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_transitions_on_one_task_give_one_success_and_one_conflict() {
    if !admitted("concurrent_transitions_on_one_task_give_one_success_and_one_conflict") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let task = TaskKey {
        instance_id: INSTANCE,
        task_path: "/t1",
    };

    // A third session holds the task row, so both transitions read version
    // 0, decide, and wait at their version-compared update.
    let mut holder = owner.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM task_state WHERE task_path = '/t1' FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let racer = |state: TaskLifecycle, name: &'static str| {
        let pool = application.pool().clone();
        tokio::spawn(async move {
            transition::apply(&pool, task, 0, move |row| {
                assert_eq!(0, row.row_version);
                Ok::<_, std::io::Error>(step(state, name))
            })
            .await
        })
    };
    let one = racer(TaskLifecycle::Underway, "underway");
    let two = racer(TaskLifecycle::Cancelled, "cancelled");
    waiting_on_the_row(&owner, 2).await;
    holder.commit().await.unwrap();
    let outcomes = [one.await.unwrap(), two.await.unwrap()];

    let applied: Vec<_> = outcomes.iter().filter_map(|o| o.as_ref().ok()).collect();
    assert_eq!(1, applied.len(), "one transition applies: {outcomes:?}");
    assert_eq!(
        1,
        outcomes
            .iter()
            .filter(|o| matches!(o, Err(TransitionError::Conflict { expected: 0 })))
            .count(),
        "the other is refused with a conflict"
    );
    assert_eq!(1, applied[0].row_version);
    assert_eq!(0, applied[0].head.seq);

    let rows = history::rows(owner.pool(), INSTANCE).await.unwrap();
    assert_eq!(1, rows.len(), "the history records the one transition");
    let (state, version): (String, i64) =
        sqlx::query_as("SELECT lifecycle_state, row_version FROM task_state")
            .fetch_one(owner.pool())
            .await
            .unwrap();
    assert_eq!(1, version);
    let Some(Event::Task(event)) = Event::decode(&rows[0].event_kind, &rows[0].body).unwrap()
    else {
        panic!("a task event");
    };
    assert_eq!(Some(state), event.lifecycle_transition_reason);

    // Two transitions racing from version 1, in whatever order they run.
    let (one, two) = tokio::join!(
        transition::apply(application.pool(), task, 1, |_| {
            Ok::<_, std::io::Error>(step(TaskLifecycle::Suspended, "suspended"))
        }),
        transition::apply(application.pool(), task, 1, |_| {
            Ok::<_, std::io::Error>(step(TaskLifecycle::Completed, "completed"))
        }),
    );
    let outcomes = [one, two];
    assert_eq!(
        1,
        outcomes.iter().filter(|o| o.is_ok()).count(),
        "{outcomes:?}"
    );
    assert_eq!(
        1,
        outcomes
            .iter()
            .filter(|o| matches!(o, Err(TransitionError::Conflict { expected: 1 })))
            .count()
    );
    assert_eq!(
        2,
        history::rows(owner.pool(), INSTANCE).await.unwrap().len()
    );
    history::verify(owner.pool(), INSTANCE).await.unwrap();

    // A stale version is refused before anything is decided.
    let behind = transition::apply(
        application.pool(),
        task,
        0,
        |_| -> Result<Step, std::io::Error> { panic!("a stale transition decides nothing") },
    )
    .await;
    assert!(matches!(
        behind,
        Err(TransitionError::Conflict { expected: 0 })
    ));
}

#[tokio::test]
async fn a_refused_or_failed_transition_stores_nothing() {
    if !admitted("a_refused_or_failed_transition_stores_nothing") {
        return;
    }
    let (postgres, owner) = migrated().await;
    instance(&owner).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    let task = TaskKey {
        instance_id: INSTANCE,
        task_path: "/t1",
    };
    let refused = transition::apply(application.pool(), task, 0, |_| {
        Err::<Step, _>(std::io::Error::other("the verb is not in the table"))
    })
    .await;
    assert!(matches!(refused, Err(TransitionError::Refused(_))));
    // A history row the store refuses rolls the state change back.
    let mut bad = step(TaskLifecycle::Underway, "underway");
    bad.record.data_category = String::new();
    let failed = transition::apply(application.pool(), task, 0, |_| {
        Ok::<_, std::io::Error>(bad)
    })
    .await;
    assert!(matches!(failed, Err(TransitionError::History(_))));
    let missing = transition::apply(
        application.pool(),
        TaskKey {
            instance_id: INSTANCE,
            task_path: "/none",
        },
        0,
        |_| Ok::<_, std::io::Error>(step(TaskLifecycle::Underway, "underway")),
    )
    .await;
    assert!(matches!(missing, Err(TransitionError::NotFound)));
    let version: i64 = sqlx::query_scalar("SELECT row_version FROM task_state")
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert_eq!(0, version, "the task did not move");
    assert_eq!(
        Vec::<history::Row>::new(),
        history::rows(owner.pool(), INSTANCE).await.unwrap()
    );
}

/// Appends a task event, a plan event and a sealed row to the chain.
async fn three_rows(application: &Store) {
    let mut tx = application.pool().begin().await.unwrap();
    history::append(
        &mut tx,
        INSTANCE,
        &record(&Event::Task(task_event(
            TaskLifecycle::Underway,
            "underway",
        ))),
    )
    .await
    .unwrap();
    let plan = TaskPlanEventRecord {
        time: Iso8601DateTime {
            value: "2026-12-10T09:31:00Z".to_owned(),
        },
        description: Some("performer allocated".to_owned()),
        details: BTreeMap::from([("performer".to_owned(), "role-1".to_owned())]),
    };
    history::append(&mut tx, INSTANCE, &record(&Event::Plan(plan)))
        .await
        .unwrap();
    history::append(
        &mut tx,
        INSTANCE,
        &Record {
            body: Body::Sealed {
                key_id: Uuid::from_u128(0xaa),
                seal_algorithm: "aes-256-gcm",
                ciphertext: vec![0xcd; 40],
            },
            ..record(&Event::Task(task_event(
                TaskLifecycle::Completed,
                "completed",
            )))
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn history_rows_carry_the_tp_event_record_fields_and_verify() {
    if !admitted("history_rows_carry_the_tp_event_record_fields_and_verify") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    three_rows(&application).await;
    let rows = history::rows(application.pool(), INSTANCE).await.unwrap();
    assert_eq!(3, rows.len());
    assert_eq!(
        Some(Event::Task(task_event(TaskLifecycle::Underway, "underway"))),
        Event::decode(&rows[0].event_kind, &rows[0].body).unwrap()
    );
    let Some(Event::Plan(plan)) = Event::decode(&rows[1].event_kind, &rows[1].body).unwrap() else {
        panic!("a plan event");
    };
    assert_eq!(
        Some("role-1"),
        plan.details.get("performer").map(String::as_str)
    );
    assert_eq!(Some("aes-256-gcm"), rows[2].seal_algorithm.as_deref());
    assert!(rows.iter().all(|row| row.hash_algorithm == "sha-256"));
    let head = history::verify(application.pool(), INSTANCE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((2, rows[2].chain_hash), (head.seq, head.chain_hash));
}

async fn chain_error(store: &Store) -> ChainError {
    match history::verify(store.pool(), INSTANCE).await {
        Err(HistoryError::Chain(error)) => error,
        other => panic!("the chain check fails: {other:?}"),
    }
}

#[tokio::test]
async fn a_removed_or_altered_history_row_is_detected_by_the_chain_check() {
    if !admitted("a_removed_or_altered_history_row_is_detected_by_the_chain_check") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    three_rows(&application).await;

    // A history row is never changed, so an alteration is a removal and a
    // forged insert, done here with the triggers off.
    run(
        &owner,
        format!(
            "ALTER TABLE history DISABLE TRIGGER history_immutable; \
             UPDATE history SET body = '\\x7b7d' WHERE instance_id = '{INSTANCE}' AND seq = 1; \
             ALTER TABLE history ENABLE TRIGGER history_immutable"
        ),
    )
    .await
    .unwrap();
    assert_eq!(ChainError::Altered { seq: 1 }, chain_error(&owner).await);

    run(
        &owner,
        format!("DELETE FROM history WHERE instance_id = '{INSTANCE}' AND seq = 1"),
    )
    .await
    .unwrap();
    assert_eq!(
        ChainError::Gap {
            expected: 1,
            found: 2
        },
        chain_error(&owner).await
    );

    run(
        &owner,
        format!("DELETE FROM history WHERE instance_id = '{INSTANCE}' AND seq = 0"),
    )
    .await
    .unwrap();
    assert_eq!(
        ChainError::Gap {
            expected: 0,
            found: 2
        },
        chain_error(&owner).await
    );
}

#[tokio::test]
async fn the_chain_check_refuses_a_row_under_an_algorithm_it_does_not_accept() {
    if !admitted("the_chain_check_refuses_a_row_under_an_algorithm_it_does_not_accept") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    three_rows(&application).await;
    // A row a later build wrote under SHA-384, which this build refuses.
    run(
        &owner,
        format!(
            "ALTER TABLE history DROP CONSTRAINT history_hash_algorithm; \
             ALTER TABLE history DISABLE TRIGGER history_immutable; \
             UPDATE history SET hash_algorithm = 'sha-384' WHERE instance_id = '{INSTANCE}' AND seq = 2; \
             ALTER TABLE history ENABLE TRIGGER history_immutable"
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        ChainError::UnknownAlgorithm { seq: 2 },
        chain_error(&owner).await
    );
}
