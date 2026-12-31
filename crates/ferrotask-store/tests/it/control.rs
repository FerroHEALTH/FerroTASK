// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `suspend_execution`, `resume_execution` and `mark_execution_in_error`
//! over the store (PROC 2.0.0 draft, "Execution operations"; "Aggregate
//! state", Suspending an execution; "Entered in error").

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::arm::events::{NotifyRefusal, Poster};
use ferrotask_engine::control::ControlError;
use ferrotask_engine::execution::Act;
use ferrotask_engine::history::Attribution;
use ferrotask_store::control;
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::timer::{self, ClaimInstant};
use ferrotask_store::timing::notify::{self, Notification};
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::{Value, json};

use crate::executor::performing::{available, perform};
use crate::executor::timers::{armed, armed_scope};
use crate::executor::{
    EXECUTION, activate, at, create, group, nurse, people, read_plan, recording, sequential, task,
    tasks, work_plan,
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
    perform(
        store,
        key,
        &plan,
        "a",
        "commence",
        read.row_version,
        Vec::new(),
    )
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
    let key = crate::support::subject_key(&store).await;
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
    let key = crate::support::subject_key(&store).await;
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

pub(crate) fn coded(code: &str) -> DvCodedText {
    serde_json::from_value(json!({
        "_type": "DV_CODED_TEXT",
        "value": code,
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": code
        }
    }))
    .unwrap()
}

/// Task `a` waits for a notification `at1` from a nurse (`at10`).
fn waiting_for_arrival() -> Value {
    let mut item = task("a");
    item["start"] = json!({
        "_type": "START_SPEC",
        "events": [{
            "_type": "NOTIFICATION_EVENT",
            "kind": coded("at1"),
            "from": {"_type": "PERFORMER_SPEC", "roles": [coded("at10")]}
        }],
        "override": "prohibited",
        "confirmation": "none"
    });
    item
}

pub(crate) async fn notify(
    store: &Store,
    key: &SubjectKey,
    kind: &str,
    roles: &[DvCodedText],
) -> Result<usize, ExecutorError> {
    let kind = coded(kind);
    let attribution = Attribution::new(EventSource::Notification, Some(nurse().actor)).unwrap();
    notify::notify(
        store.pool(),
        &FixtureCdr::default(),
        EXECUTION,
        Notification {
            kind: &kind,
            poster: Poster {
                roles,
                function: None,
                location: None,
                organisation: None,
                party: None,
            },
            attribution: &attribution,
            reason: None,
            appointment: None,
        },
        &"2027-01-04T12:00:00Z[UTC]".parse().unwrap(),
        recording(key),
    )
    .await
    .map(|(_, moved)| moved)
}

async fn notifications(owner: &Store) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM history WHERE instance_id = $1 AND event_kind = 'OCCURRENCE_EVENT'",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_notification_from_a_party_its_from_admits_enables_the_waiting_task() {
    if !admitted("a_notification_from_a_party_its_from_admits_enables_the_waiting_task") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = work_plan(&group("body", "sequential", &[waiting_for_arrival()]));
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    assert_eq!(
        vec![("a".to_owned(), 1, "planned".to_owned(), false)],
        tasks(&store, &key).await
    );
    let before = notifications(&owner).await;
    assert!(
        matches!(
            notify(&store, &key, "at1", &[coded("at11")]).await,
            Err(ExecutorError::Notify(NotifyRefusal::NotAllowed))
        ),
        "a poster the event's from does not admit is refused"
    );
    assert_eq!(before, notifications(&owner).await, "nothing is recorded");
    assert_eq!(0, notify(&store, &key, "at2", &[]).await.unwrap());
    assert_eq!(
        before + 1,
        notifications(&owner).await,
        "a notification nothing waits for is recorded"
    );
    assert_eq!(
        1,
        notify(&store, &key, "at1", &[coded("at10")]).await.unwrap()
    );
    assert_eq!(
        vec![("a".to_owned(), 1, "available".to_owned(), false)],
        tasks(&store, &key).await
    );
}
