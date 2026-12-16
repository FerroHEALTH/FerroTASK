// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A performer's transition stored with its entries under the row
//! version, a held task's hold released, and a replacement's version
//! (PROC 2.0.0 draft, "Task lifecycle").

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::execution::{Act, Concept, Ending, Loaded};
use ferrotask_store::execution::{self};
use ferrotask_store::executor::ending::Replacing;
use ferrotask_store::executor::{self, ExecutorError};
use ferrotask_store::history::{self};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::records::{self};
use crate::support::{admitted, login_as, migrated, run};

use super::timers::task_uuid;
use super::{
    EXECUTION, activate, at, create, ehr, group, kinds, move_task, nurse, people, read_plan,
    recording, sequential, task, work_plan,
};

/// A group-subject execution beside [`EXECUTION`].
pub(crate) const GROUP: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0f0e);

/// A performable task `id` that commits through an `ENTRY_ACTION`.
pub(crate) fn committing(id: &str) -> Value {
    let mut item = task(id);
    item["action"] = json!({
        "_type": "ENTRY_ACTION",
        "template_id": {"_type": "TEMPLATE_ID", "value": "fluids.administration.v1"}
    });
    item
}

/// An entry the CDR holds in [`EHR`].
pub(super) fn entry() -> openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef
{
    serde_json::from_value(json!({
        "_type": "LOCATABLE_REF",
        "namespace": "local",
        "type": "ACTION",
        "id": {"_type": "OBJECT_VERSION_ID", "value": "8849182c-82ad-4088-a07f-48ead4180515::cdr.example::1"},
        "path": "/content[openEHR-EHR-ACTION.medication.v1]"
    }))
    .unwrap()
}

/// The task execution of item `item`, number 1, as stored.
pub(super) async fn stored_task(store: &Store, key: &SubjectKey, item: &str) -> TaskExecution {
    let mut conn = store.pool().acquire().await.unwrap();
    let stored = execution::item(&mut conn, task_uuid(store, key, item, 1).await, Some(key))
        .await
        .unwrap();
    let ItemExecution::TaskExecution(task) = stored.record else {
        panic!("a task execution");
    };
    *task
}

/// The last event of [`EXECUTION`]'s history, a task's move, opened with
/// `key` when it is sealed.
pub(super) async fn last_transition(
    store: &Store,
    key: &SubjectKey,
) -> openehr_proc::draft::proc_2_0::history::task_transition_event::TaskTransitionEvent {
    let rows = history::rows(store.pool(), EXECUTION).await.unwrap();
    let last = rows.last().unwrap();
    let body = match &last.seal_algorithm {
        Some(algorithm) => key
            .open(history::BODY_COLUMN, algorithm, &last.body)
            .unwrap()
            .to_vec(),
        None => last.body.clone(),
    };
    let Some(ExecutionEvent::TaskTransitionEvent(event)) =
        history::decode(&last.event_kind, &body).unwrap()
    else {
        panic!("a TASK_TRANSITION_EVENT");
    };
    *event
}

/// Reads task `item`, number 1, which the engine enabled when it was
/// reached, as it has no start condition.
pub(crate) async fn available(
    store: &Store,
    key: &SubjectKey,
    item: &str,
) -> executor::task::TaskRead {
    let read = executor::task::read_task(
        store.pool(),
        task_uuid(store, key, item, 1).await,
        Some(key),
    )
    .await
    .unwrap();
    assert_eq!("available", read.task.state.as_str());
    read
}

/// Runs a nurse's `transition` of task `item` by `verb` at the row version
/// `expected`, with `entries`.
pub(crate) async fn perform(
    store: &Store,
    key: &SubjectKey,
    plan: &WorkPlan,
    item: &str,
    verb: &str,
    expected: i64,
    entries: Vec<openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef>,
) -> Result<ferrotask_store::transition::Applied, ExecutorError> {
    let (caller, at) = (nurse(), at());
    let verb = serde_json::from_value(json!(verb)).unwrap();
    executor::task::transition(
        store.pool(),
        &FixtureCdr::default(),
        executor::task::Transitioning {
            task: task_uuid(store, key, item, 1).await,
            expected,
            verb: &verb,
            definition: plan,
            task_definitions: &[],
            entries,
            rights: ferrotask_engine::perform::Rights::default(),
            comment: None,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        recording(key),
    )
    .await
}

#[tokio::test]
async fn a_performer_s_transition_stores_the_move_with_its_entries_under_the_row_version() {
    if !admitted("a_performer_s_transition_stores_the_move_with_its_entries_under_the_row_version")
    {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let plan = work_plan(&group("body", "parallel", &[committing("a"), task("b")]));
    records::artefact(&owner, &plan).await;
    let key = crate::support::subject_key();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();

    let read = executor::task::read_task(
        store.pool(),
        task_uuid(&store, &key, "a", 1).await,
        Some(&key),
    )
    .await
    .unwrap();
    assert_eq!(
        Some(ehr()),
        read.home,
        "an individual's task commits to its EHR"
    );
    assert_eq!(EXECUTION, read.execution_id);

    let commenced = perform(
        &store,
        &key,
        &plan,
        "a",
        "commence",
        read.row_version,
        Vec::new(),
    )
    .await
    .unwrap();
    assert_eq!(read.row_version + 1, commenced.row_version);
    assert!(
        matches!(
            perform(
                &store,
                &key,
                &plan,
                "a",
                "commence",
                read.row_version,
                Vec::new()
            )
            .await,
            Err(ExecutorError::Conflict { .. })
        ),
        "a move at a stale row version is refused, so it is applied once"
    );

    perform(
        &store,
        &key,
        &plan,
        "a",
        "finish",
        commenced.row_version,
        vec![entry()],
    )
    .await
    .unwrap();
    let done = stored_task(&store, &key, "a").await;
    assert_eq!("completed", done.state.as_str());
    assert_eq!(Some(vec![entry()]), done.entries);
    assert!(done.start_time.is_some() && done.end_time.is_some());
    let event = last_transition(&store, &key).await;
    assert_eq!(
        serde_json::to_value(vec![entry()]).unwrap(),
        event.change.as_deref().unwrap()["entries"],
        "finish records the entries"
    );
    assert_eq!(Some(nurse().actor), event.actor.map(|actor| *actor));
    history::verify(store.pool(), EXECUTION).await.unwrap();

    let b = available(&store, &key, "b").await;
    assert!(
        matches!(
            perform(
                &store,
                &key,
                &plan,
                "b",
                "cancel",
                b.row_version,
                vec![entry()]
            )
            .await,
            Err(ExecutorError::Transition(
                ferrotask_engine::perform::TransitionRefusal::EntriesNeedCommit
            ))
        ),
        "a task that commits nothing records no entries"
    );
}

#[tokio::test]
async fn a_performer_ending_a_held_task_releases_its_hold() {
    if !admitted("a_performer_ending_a_held_task_releases_its_hold") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let plan = sequential();
    records::artefact(&owner, &plan).await;
    let key = crate::support::subject_key();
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
    let read = executor::task::read_task(
        store.pool(),
        task_uuid(&store, &key, "a", 1).await,
        Some(&key),
    )
    .await
    .unwrap();
    perform(
        &store,
        &key,
        &plan,
        "a",
        "finish",
        read.row_version,
        Vec::new(),
    )
    .await
    .unwrap();
    let holds: Vec<String> =
        sqlx::query_scalar("SELECT hold_state FROM hold WHERE execution_id = $1")
            .bind(EXECUTION)
            .fetch_all(owner.pool())
            .await
            .unwrap();
    assert_eq!(vec!["released".to_owned()], holds);
    assert_eq!(
        Some("RECORD_EVENT HOLD"),
        kinds(&store, &key).await.last().map(String::as_str),
        "the hold's release follows the move"
    );
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

/// Stores an approved artefact declaring the complete identifier
/// `declared_id`, with `canonical` bytes, under their SHA-256.
pub(super) async fn declared(store: &Store, declared_id: &str, version: &str, canonical: &str) {
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256({canonical}), 'tp', '{declared_id}', '{version}', {canonical}, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
             INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (sha256({canonical}), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])"
        ),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_replacement_takes_a_newer_version_of_the_complete_identifier_and_no_other_concept() {
    if !admitted(
        "a_replacement_takes_a_newer_version_of_the_complete_identifier_and_no_other_concept",
    ) {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let plan = sequential();
    let namespace = "org.example.hospital::openEHR-PROC-WORK_PLAN";
    declared(
        &store,
        &format!("{namespace}.sepsis_screening.v1.0.0"),
        "1.0.0",
        &crate::support::bytea(&serde_json::to_vec(&plan).unwrap()),
    )
    .await;
    declared(
        &store,
        &format!("{namespace}.sepsis_screening.v1.1.0"),
        "1.1.0",
        "'\\x7b7d'",
    )
    .await;
    declared(
        &store,
        &format!("{namespace}.fluid_balance.v1.1.0"),
        "1.1.0",
        "'\\x7b7e7d'",
    )
    .await;
    let key = crate::support::subject_key();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let (caller, at) = (nurse(), at());
    let replace = |artefact: &'static [u8; 32], value: &str| {
        let definition: DefinitionId = serde_json::from_value(json!({
            "_type": "DEFINITION_ID",
            "value": value
        }))
        .unwrap();
        (artefact, definition)
    };
    for (artefact, definition, replaced) in [
        {
            let (artefact, definition) = replace(
                &crate::support::FLUID_BALANCE,
                &format!("{namespace}.fluid_balance.v1.1.0"),
            );
            (artefact, definition, false)
        },
        {
            let (artefact, definition) = replace(
                &crate::support::EMPTY_OBJECT,
                &format!("{namespace}.sepsis_screening.v1.1.0"),
            );
            (artefact, definition, true)
        },
    ] {
        let deployment = records::held_deployment(&store, artefact).await;
        let outcome = executor::ending::replace(
            store.pool(),
            Replacing {
                execution: EXECUTION,
                definition: &definition,
                artefact,
                loaded: Loaded::Usable,
                concept: Concept::Same,
                manifest: None,
                modules: None,
                act: Act {
                    caller: &caller,
                    at: &at,
                    reason: None,
                },
                deployed: &deployment,
            },
            &people,
            recording(&key),
        )
        .await;
        if replaced {
            outcome.unwrap();
        } else {
            assert!(
                matches!(
                    outcome,
                    Err(ExecutorError::Execution(
                        execution::ExecutionError::NotANewVersion
                    ))
                ),
                "another concept is no newer version: {outcome:?}"
            );
        }
    }
    assert_eq!(
        ExecutionStatus::Abandoned,
        read_plan(&store, &key).await.record.status,
        "a newer version of the complete identifier replaces the execution"
    );
}
