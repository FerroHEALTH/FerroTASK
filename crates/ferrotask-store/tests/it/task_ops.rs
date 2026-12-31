// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `set_business_status`, `set_priority` and `acknowledge_hold` over the
//! store (PROC 2.0.0 draft, "Task operations" and `HOLD`).

use ferrotask_engine::execution::{Act, Ending};
use ferrotask_engine::moves::hold::HoldRefusal;
use ferrotask_store::acknowledge::{self, AcknowledgeError, Acknowledging};
use ferrotask_store::codes::{self, CodeError, Coded, Setting};
use ferrotask_store::execution;
use ferrotask_store::executor;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde_json::json;

use crate::executor::timers::task_uuid;
use crate::executor::{
    EXECUTION, activate, at, create, move_task, nurse, people, recording, sequential, tasks,
};
use crate::support::{admitted, login_as, migrated};

#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn coded(code: &str) -> DvCodedText {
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

fn now() -> jiff::ZonedDateTime {
    "2027-01-04T12:00:00Z[UTC]".parse().unwrap()
}

async fn row_version(store: &Store, key: &SubjectKey, item: &str) -> i64 {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::item(&mut conn, task_uuid(store, key, item, 1).await, Some(key))
        .await
        .unwrap()
        .row_version
}

async fn set(
    store: &Store,
    key: &SubjectKey,
    expected: i64,
    code: &DvCodedText,
) -> Result<(), CodeError> {
    let task = task_uuid(store, key, "a", 1).await;
    let actor = nurse().actor;
    let now = now();
    let mut tx = store.pool().begin().await.unwrap();
    codes::set_in(
        &mut tx,
        Setting {
            task,
            expected,
            change: Coded::BusinessStatus(Some(code)),
            source: EventSource::Performer,
            actor: &actor,
            reason: None,
            now: &now,
        },
        recording(key),
    )
    .await?;
    tx.commit().await.unwrap();
    Ok(())
}

#[tokio::test]
async fn a_business_status_is_set_on_an_open_task_under_its_row_version() {
    if !admitted("a_business_status_is_set_on_an_open_task_under_its_row_version") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let read = row_version(&store, &key, "a").await;
    assert!(matches!(
        set(&store, &key, read + 1, &coded("in_transit")).await,
        Err(CodeError::Conflict { .. })
    ));
    set(&store, &key, read, &coded("in_transit")).await.unwrap();
    let mut conn = store.pool().acquire().await.unwrap();
    let stored = execution::item(&mut conn, task_uuid(&store, &key, "a", 1).await, Some(&key))
        .await
        .unwrap();
    drop(conn);
    let ItemExecution::TaskExecution(task) = stored.record else {
        panic!("a task execution");
    };
    assert_eq!(
        Some(coded("in_transit")),
        task.business_status.map(|code| *code)
    );
    assert_eq!(read + 1, stored.row_version);
    move_task(&store, &key, "a", "cancel", "cancelled").await;
    let read = row_version(&store, &key, "a").await;
    assert!(
        matches!(
            set(&store, &key, read, &coded("arrived")).await,
            Err(CodeError::Terminal(_))
        ),
        "a terminal task is refused"
    );
}

async fn acknowledge(
    store: &Store,
    key: &SubjectKey,
    hold: &str,
    may_reassign: bool,
) -> Result<(), AcknowledgeError> {
    let actor = nurse().actor;
    let now = now();
    acknowledge::acknowledge(
        store.pool(),
        &FixtureCdr::default(),
        Acknowledging {
            hold,
            actor: &actor,
            may_reassign,
            now: &now,
            comment: None,
        },
        recording(key),
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn an_acknowledged_hold_applies_its_outcome_for_an_entitled_caller_once() {
    if !admitted("an_acknowledged_hold_applies_its_outcome_for_an_entitled_caller_once") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    move_task(&store, &key, "a", "commence", "underway").await;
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
    let hold: String = sqlx::query_scalar("SELECT hold_id FROM hold WHERE execution_id = $1")
        .bind(EXECUTION)
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert!(
        matches!(
            acknowledge(&store, &key, &hold, false).await,
            Err(AcknowledgeError::Refused(HoldRefusal::NotEntitled))
        ),
        "a caller who neither owns the task nor may reassign it is refused"
    );
    acknowledge(&store, &key, &hold, true).await.unwrap();
    assert_eq!(
        vec![("a".to_owned(), 1, "abandoned".to_owned(), false)],
        tasks(&store, &key).await,
        "the hold's outcome is applied"
    );
    let state: String = sqlx::query_scalar("SELECT hold_state FROM hold WHERE hold_id = $1")
        .bind(&hold)
        .fetch_one(owner.pool())
        .await
        .unwrap();
    assert_eq!("acknowledged", state);
    assert!(
        matches!(
            acknowledge(&store, &key, &hold, true).await,
            Err(AcknowledgeError::Refused(HoldRefusal::NotOpen(_)))
        ),
        "a hold is acknowledged once"
    );
}
