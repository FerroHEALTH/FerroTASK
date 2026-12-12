// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `suspend_execution`, `resume_execution` and `mark_execution_in_error`
//! over the store (PROC 2.0.0 draft, "Execution operations"; "Aggregate
//! state", Suspending an execution; "Entered in error").

use ferrotask_engine::control::ControlError;
use ferrotask_engine::execution::Act;
use ferrotask_store::control;
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::timer::{self, ClaimInstant};
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;

use crate::executor::{
    EXECUTION, activate, armed, armed_scope, at, available, create, nurse, people, perform,
    read_plan, recording, sequential, tasks,
};
use crate::support::{admitted, login_as, migrated};

/// Whether a timer of [`EXECUTION`] is claimable a day after it fell due.
async fn claimable(store: &Store) -> bool {
    let mut tx = store.pool().begin().await.unwrap();
    let claimed = timer::claim_due(
        &mut tx,
        "replica",
        ClaimInstant::At("2027-01-06T12:00:00Z".parse().unwrap()),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    claimed.is_some_and(|due| due.execution_id == EXECUTION)
}

async fn suspended_rows(owner: &Store) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM suspension WHERE execution_id = $1")
        .bind(EXECUTION)
        .fetch_one(owner.pool())
        .await
        .unwrap()
}

/// Creates and activates [`EXECUTION`] and starts its first task, `a`.
async fn started(store: &Store, key: &SubjectKey) {
    let plan = sequential();
    create(store, &plan, key).await.unwrap();
    activate(store, &plan, key).await.unwrap();
    let read = available(store, key, "a").await;
    perform(store, key, &plan, "a", "commence", read.row_version, Vec::new())
        .await
        .unwrap();
}

async fn suspend(store: &Store, key: &SubjectKey) -> Result<(), ExecutorError> {
    let (caller, at) = (nurse(), at());
    control::suspend(
        store.pool(),
        &FixtureCdr::default(),
        EXECUTION,
        &people,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(key),
    )
    .await
    .map(|_| ())
}

async fn resume(store: &Store, key: &SubjectKey) -> Result<(), ExecutorError> {
    let (caller, at) = (nurse(), at());
    control::resume(
        store.pool(),
        &FixtureCdr::default(),
        EXECUTION,
        &people,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(key),
    )
    .await
    .map(|_| ())
}

async fn mark(store: &Store, key: &SubjectKey, may_correct: bool) -> Result<(), ExecutorError> {
    let (caller, at) = (nurse(), at());
    control::mark_in_error(
        store.pool(),
        EXECUTION,
        &people,
        may_correct,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(key),
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn a_suspension_holds_the_timers_and_the_resumption_resumes_what_it_suspended() {
    if !admitted("a_suspension_holds_the_timers_and_the_resumption_resumes_what_it_suspended") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = SubjectKey::generate().unwrap();
    started(&store, &key).await;
    armed_scope(&store).await;
    assert!(claimable(&store).await, "an active execution's timer fires");

    suspend(&store, &key).await.unwrap();
    assert_eq!(
        ExecutionStatus::Suspended,
        read_plan(&store, &key).await.record.status
    );
    assert_eq!(
        vec![("a".to_owned(), 1, "suspended".to_owned(), false)],
        tasks(&store, &key).await
    );
    assert_eq!(1, suspended_rows(&owner).await);
    assert!(
        !claimable(&store).await,
        "no timer of a suspended execution fires"
    );
    assert!(
        matches!(
            suspend(&store, &key).await,
            Err(ExecutorError::Control(ControlError::NotActive(
                ExecutionStatus::Suspended
            )))
        ),
        "a suspended execution is not suspended again"
    );

    resume(&store, &key).await.unwrap();
    assert_eq!(
        ExecutionStatus::Active,
        read_plan(&store, &key).await.record.status
    );
    assert_eq!(
        vec![("a".to_owned(), 1, "underway".to_owned(), false)],
        tasks(&store, &key).await
    );
    assert_eq!(0, suspended_rows(&owner).await);
    assert!(
        claimable(&store).await,
        "the timer that fell due fires once the execution resumes"
    );
    assert!(
        matches!(
            resume(&store, &key).await,
            Err(ExecutorError::Control(ControlError::NotSuspended(
                ExecutionStatus::Active
            )))
        ),
        "an active execution is not resumed"
    );
}

#[tokio::test]
async fn mark_in_error_moves_every_open_record_and_disarms_the_timers() {
    if !admitted("mark_in_error_moves_every_open_record_and_disarms_the_timers") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = SubjectKey::generate().unwrap();
    started(&store, &key).await;
    armed_scope(&store).await;
    assert!(
        matches!(
            mark(&store, &key, false).await,
            Err(ExecutorError::Control(ControlError::NoRightToCorrect))
        ),
        "a caller without the right to correct records is refused"
    );
    assert_eq!(
        ExecutionStatus::Active,
        read_plan(&store, &key).await.record.status
    );

    mark(&store, &key, true).await.unwrap();
    assert_eq!(
        ExecutionStatus::EnteredInError,
        read_plan(&store, &key).await.record.status
    );
    assert_eq!(
        vec![("a".to_owned(), 1, "entered_in_error".to_owned(), false)],
        tasks(&store, &key).await
    );
    let groups: Vec<String> = sqlx::query_scalar(
        "SELECT state FROM item_execution WHERE execution_id = $1 AND is_group ORDER BY item_id",
    )
    .bind(EXECUTION)
    .fetch_all(owner.pool())
    .await
    .unwrap();
    assert_eq!(vec!["entered_in_error".to_owned()], groups);
    assert_eq!((0, 0), armed(&owner).await, "every scope is left");
    assert!(
        matches!(
            mark(&store, &key, true).await,
            Err(ExecutorError::Control(ControlError::InError))
        ),
        "an execution is marked in error once"
    );
}
