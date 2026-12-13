// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Synthetic PROC 2.0.0 execution records for the store's suite, written as
//! canonical JSON and read through the generated classes, and an execution
//! seeded through the store's own writes. Every id is synthetic and no
//! record holds a clinical value.

use ferrotask_engine::history::Pending;
use ferrotask_store::execution::{self, Change, Write};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::transition::Recording;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use serde_json::json;
use uuid::Uuid;

use crate::events::{self, TIME, event, id};
use crate::support::run;

/// The content hash of the definition version every seeded execution runs.
pub(crate) const DEFINITION: [u8; 32] = [0xaa; 32];

/// The EHR of every individual execution of the suite.
pub(crate) const EHR: &str = "8f6e3b4c-1a2d-4e5f-9a0b-0c1d2e3f4a5b";

/// The task plan execution of a seeded execution `execution`.
#[must_use]
pub(crate) fn plan_of(execution: Uuid) -> Uuid {
    Uuid::from_u128(execution.as_u128() ^ 0x0000_0000_0000_0000_0000_0000_0000_0100)
}

/// The task execution of a seeded execution `execution`, item `t1`.
#[must_use]
pub(crate) fn task_of(execution: Uuid) -> Uuid {
    Uuid::from_u128(execution.as_u128() ^ 0x0000_0000_0000_0000_0000_0000_0000_0200)
}

/// The recording of every seeded write, sealing under `key` when given.
#[must_use]
pub(crate) fn recording(key: Option<&SubjectKey>) -> Recording<'_> {
    Recording {
        data_category: "default",
        subject: key,
        service: Some(crate::support::SERVICE),
        keyring: None,
    }
}

/// Stores `plan` as the artefact [`definition`] approves, its canonical
/// bytes the plan's JSON, as the schema owner `owner`.
pub(crate) async fn artefact(owner: &Store, plan: &WorkPlan) {
    run(
        owner,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode(repeat('aa', 32), 'hex'), 'tp', 'plan', '1.0.0', {}, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))",
            crate::support::bytea(&serde_json::to_vec(plan).unwrap())
        ),
    )
    .await
    .unwrap();
}

/// Uploads and approves `plan` as [`DEFINITION`], its canonical bytes the
/// plan's JSON, once per database, so the engine reads the definition its
/// executions run.
pub(crate) async fn definition_of(store: &Store, plan: &WorkPlan) {
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (decode(repeat('aa', 32), 'hex'), 'tp', 'plan', '1.0.0', {}, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')) \
             ON CONFLICT DO NOTHING",
            crate::support::bytea(&serde_json::to_vec(plan).unwrap())
        ),
    )
    .await
    .unwrap();
    definition(store).await;
}

/// Uploads and approves [`DEFINITION`], once per database: a work plan
/// whose plan `p1` holds the task `t1` the seeded records name, so a step
/// that reads the definition reads one.
pub(crate) async fn definition(store: &Store) {
    let plan = crate::executor::work_plan(&crate::executor::group(
        "body",
        "parallel",
        &[crate::executor::task("t1")],
    ));
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (decode(repeat('aa', 32), 'hex'), 'tp', 'plan', '1.0.0', {}, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')) \
         ON CONFLICT DO NOTHING; \
         INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
         SELECT decode(repeat('aa', 32), 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[] \
         WHERE NOT EXISTS (SELECT FROM approval WHERE artefact_hash = decode(repeat('aa', 32), 'hex'))",
            crate::support::bytea(&serde_json::to_vec(&plan).unwrap())
        ),
    )
    .await
    .unwrap();
}

/// A work plan execution `execution` in `status`, of an individual with
/// [`EHR`] when `individual`, else of a group.
#[must_use]
pub(crate) fn work_plan(execution: Uuid, status: &str, individual: bool) -> WorkPlanExecution {
    let mut record = json!({
        "_type": "WORK_PLAN_EXECUTION",
        "uid": id(execution),
        "definition": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0"},
        "subject_kind": if individual { "individual" } else { "group" },
        "subject": {"_type": "PARTY_SELF"},
        "time_zone": "Europe/Amsterdam",
        "status": status,
        "created_time": {"_type": "Iso8601_date_time", "value": TIME},
        "history_head": id(Uuid::nil())
    });
    if individual {
        record["ehr_id"] = json!({"_type": "HIER_OBJECT_ID", "value": EHR});
    }
    serde_json::from_value(record).unwrap()
}

/// The task plan execution `plan` of plan `p1` in `execution`, in `status`.
#[must_use]
pub(crate) fn task_plan(plan: Uuid, execution: Uuid, status: &str) -> TaskPlanExecution {
    serde_json::from_value(json!({
        "_type": "TASK_PLAN_EXECUTION",
        "uid": id(plan),
        "work_plan_execution": id(execution),
        "plan_id": "p1",
        "execution_number": 1,
        "status": status
    }))
    .unwrap()
}

/// The task execution `task` of item `t1` in the plan execution `plan`, in
/// `state`, with a patient focus when `focused`.
#[must_use]
pub(crate) fn task(task: Uuid, plan: Uuid, state: &str, focused: bool) -> ItemExecution {
    let mut record = json!({
        "_type": "TASK_EXECUTION",
        "uid": id(task),
        "plan_execution": id(plan),
        "item_id": "t1",
        "execution_number": 1,
        "discretionary": false,
        "state": state
    });
    if focused {
        record["ehr_id"] = json!({"_type": "HIER_OBJECT_ID", "value": EHR});
    }
    serde_json::from_value(record).unwrap()
}

/// The creation of the work plan execution `execution`, naming its EHR
/// when `individual`.
#[must_use]
pub(crate) fn created(execution: Uuid, individual: bool) -> ExecutionEvent {
    let mut fields = json!({
        "target": id(execution), "to_status": "planned",
        "definition": {"_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0"},
        "subject_kind": if individual { "individual" } else { "group" },
        "subject": {"_type": "PARTY_SELF"},
        "time_zone": "Europe/Amsterdam"
    });
    if individual {
        fields["ehr_id"] = json!({"_type": "HIER_OBJECT_ID", "value": EHR});
    }
    event("WORK_PLAN_EXECUTION_CREATED_EVENT", 0, &fields)
}

/// The creation of the task plan execution `plan` in `status`.
#[must_use]
pub(crate) fn plan_created(plan: Uuid, status: &str) -> ExecutionEvent {
    event(
        "TASK_PLAN_EXECUTION_CREATED_EVENT",
        0,
        &json!({"target": id(plan), "to_status": status, "plan_id": "p1", "execution_number": 1}),
    )
}

/// The creation of the task execution `task` of `t1` in `plan`, in `state`.
#[must_use]
pub(crate) fn item_created(task: Uuid, plan: Uuid, state: &str) -> ExecutionEvent {
    event(
        "ITEM_EXECUTION_CREATED_EVENT",
        0,
        &json!({
            "item_execution": id(task), "item_id": "t1", "execution_number": 1,
            "to_state": state, "plan_execution": id(plan), "is_group": false,
            "discretionary": false
        }),
    )
}

/// Admits each event of `events` into the history model.
#[must_use]
pub(crate) fn pending(events: impl IntoIterator<Item = ExecutionEvent>) -> Vec<Pending> {
    events
        .into_iter()
        .map(|event| Pending::new(event).unwrap())
        .collect()
}

/// Seeds the work plan execution `execution`, `active`, with its plan
/// execution `p1` and one task execution `t1` in `state`, through the
/// store's own writes; individual and sealed under `key` when given, else
/// of a group in the clear.
pub(crate) async fn seed(store: &Store, execution: Uuid, key: Option<&SubjectKey>, state: &str) {
    seed_with(store, execution, key, state, key.is_some(), false).await;
}

/// Seeds as [`seed`] does, of an individual when `individual`, and the task
/// execution with a patient focus on [`EHR`], sealed under `key`, when
/// `focused`.
pub(crate) async fn seed_with(
    store: &Store,
    execution: Uuid,
    key: Option<&SubjectKey>,
    state: &str,
    individual: bool,
    focused: bool,
) {
    definition(store).await;
    let plan = plan_of(execution);
    let task = task_of(execution);
    let mut tx = store.pool().begin().await.unwrap();
    execution::create(
        &mut tx,
        &DEFINITION,
        &work_plan(execution, "planned", individual),
        pending([created(execution, individual)]),
        recording(key),
    )
    .await
    .unwrap();
    let active = work_plan(execution, "active", individual);
    let task_plan = task_plan(plan, execution, "active");
    let item = self::task(task, plan, state, focused);
    execution::write(
        &mut tx,
        execution,
        &Change {
            work_plan: Some((&active, 0)),
            plans: vec![Write::New(&task_plan)],
            items: vec![Write::New(&item)],
            values: Vec::new(),
        },
        pending([
            events::status(0, execution, "planned", "active", None),
            plan_created(plan, "active"),
            item_created(task, plan, state),
        ]),
        recording(key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}
