// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! After a restore, a task the CDR shows done in the lost window is recorded
//! as completed with the version found, and offered to no one
//! (`docs/architecture.md` section 25.1, step 4).

use ferrotask_store::done::{Recovered, record};
use ferrotask_store::history;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use uuid::Uuid;

use crate::records::{EHR, seed, task_of};
use crate::support::{admitted, login_as, migrated};

const DONE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0d01);
const STARTED: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0d02);
const LOST: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0d03);
const VERSION: &str = "8849182c-82ad-4088-a07f-48ead4180515::ferroehr.test::1";

fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

fn commit(execution: Uuid) -> Recovered {
    Recovered {
        execution,
        item_id: "t1".to_owned(),
        execution_number: 1,
        version: VERSION.to_owned(),
        entry_class: "OBSERVATION".to_owned(),
    }
}

async fn state(store: &Store, key: &SubjectKey, execution: Uuid) -> (String, Option<usize>) {
    let mut connection = store.pool().acquire().await.unwrap();
    let stored = ferrotask_store::execution::item(&mut connection, task_of(execution), Some(key))
        .await
        .unwrap();
    let ItemExecution::TaskExecution(task) = stored.record else {
        panic!("a task");
    };
    (
        task.state.as_str().to_owned(),
        task.entries.map(|entries| entries.len()),
    )
}

#[tokio::test]
async fn a_task_the_cdr_shows_done_is_completed_with_the_version_and_offered_to_no_one() {
    if !admitted("a_task_the_cdr_shows_done_is_completed_with_the_version_and_offered_to_no_one") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    // NOTE: PROC 2.0.0 draft, "Group subjects": a task that commits to an EHR has one, so its record is sealed under that EHR's key.
    let lookup = LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap();
    let key = subject::key_for(application.pool(), EHR, &lookup, &kek())
        .await
        .unwrap();
    seed(&application, DONE, Some(&key), "available").await;
    seed(&application, STARTED, Some(&key), "underway").await;
    let before = history::rows(application.pool(), DONE).await.unwrap().len();

    let done = record(
        application.pool(),
        &kek(),
        &[commit(DONE), commit(STARTED), commit(LOST)],
    )
    .await
    .unwrap();
    assert_eq!(
        vec![task_of(DONE), task_of(STARTED)],
        done.iter()
            .map(|one| one.item_execution)
            .collect::<Vec<_>>(),
        "an execution the store does not hold is the lost-execution step's"
    );
    for execution in [DONE, STARTED] {
        assert_eq!(
            ("completed".to_owned(), Some(1)),
            state(&application, &key, execution).await,
            "completed, naming the entry the CDR holds"
        );
    }
    let rows = history::rows(application.pool(), DONE).await.unwrap();
    assert_eq!(before + 1, rows.len());
    assert_eq!(
        "TASK_TRANSITION_EVENT",
        rows.last().unwrap().event_kind,
        "the completion is in the history"
    );

    assert!(
        record(application.pool(), &kek(), &[commit(DONE)])
            .await
            .unwrap()
            .is_empty(),
        "a completed task is not completed again"
    );
}
