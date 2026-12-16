// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Synthetic PROC 2.0.0 execution records for the store's suite, written as
//! canonical JSON and read through the generated classes, and an execution
//! seeded through the store's own writes. Every id is synthetic and no
//! record holds a clinical value.

use ferrotask_engine::history::Pending;
use ferrotask_store::deployment::{Deployed, DeploymentId};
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
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use crate::events::{self, TIME, id};
use crate::support::run;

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
        subject: key,
        service: Some(crate::support::SERVICE),
        keyring: None,
    }
}

/// A deployment of the artefact `hash` at its first version, retained as
/// the data category `local|default`, as the `deployment` table holds it.
pub(crate) async fn deployed(store: &Store, hash: &[u8; 32]) -> Deployed {
    let id: String = sqlx::query_scalar(
        "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) \
         VALUES (gen_random_uuid(), 1, $1, $2::jsonb, 'deployer', decode(repeat('dd', 32), 'hex')) \
         RETURNING deployment_id::text",
    )
    .bind(hash.as_slice())
    .bind(
        r#"{"_type": "DEPLOYMENT", "definition": "plan", "data_category": {"terminology_id": "local", "code_string": "default"}}"#,
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    Deployed {
        deployment: DeploymentId::new(id),
        version: 1,
    }
}

/// A deployment as [`deployed`] makes when the store holds the artefact
/// `artefact`, else one the store does not hold, for a case refused before
/// the deployment is read.
pub(crate) async fn held_deployment(store: &Store, artefact: &[u8; 32]) -> Deployed {
    let held: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM artefact WHERE content_hash = $1)")
            .bind(artefact.as_slice())
            .fetch_one(store.pool())
            .await
            .unwrap();
    if held {
        deployed(store, artefact).await
    } else {
        Deployed {
            deployment: DeploymentId::new(Uuid::nil().to_string()),
            version: 1,
        }
    }
}

/// A deployment as [`deployed`] makes, of the artefact whose content hash
/// is the hexadecimal `hash`.
pub(crate) async fn deployed_hex(store: &Store, hash: &str) -> Deployed {
    let hash: [u8; 32] = hex::decode(hash).unwrap().try_into().unwrap();
    deployed(store, &hash).await
}

/// Stores `plan` as the Task Planning artefact `plan`, under the SHA-256 of
/// its canonical bytes as an upload does, and returns that content hash.
pub(crate) async fn artefact(store: &Store, plan: &WorkPlan) -> [u8; 32] {
    let bytes = serde_json::to_vec(plan).unwrap();
    let canonical = crate::support::bytea(&bytes);
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256({canonical}), 'tp', 'plan', '1.0.0', {canonical}, ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')) \
             ON CONFLICT DO NOTHING"
        ),
    )
    .await
    .unwrap();
    Sha256::digest(&bytes).into()
}

/// Approves the artefact `hash` once.
async fn approved(store: &Store, hash: &[u8; 32]) {
    run(
        store,
        format!(
            "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             SELECT {hash}, 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{{}}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[] \
             WHERE NOT EXISTS (SELECT FROM approval WHERE artefact_hash = {hash})",
            hash = crate::support::bytea(hash)
        ),
    )
    .await
    .unwrap();
}

/// Uploads and approves `plan`, and returns its content hash.
pub(crate) async fn definition_of(store: &Store, plan: &WorkPlan) -> [u8; 32] {
    let hash = artefact(store, plan).await;
    approved(store, &hash).await;
    hash
}

/// The definition the seeded executions of a database run, approved: the
/// first Task Planning artefact `plan` it holds, or else a work plan whose
/// plan `p1` holds the task `t1` the seeded records name, uploaded now.
pub(crate) async fn definition(store: &Store) -> [u8; 32] {
    let first = || async {
        sqlx::query_scalar::<_, Vec<u8>>(
            "SELECT content_hash FROM artefact WHERE kind = 'tp' AND declared_id = 'plan' \
             ORDER BY uploaded_at, content_hash LIMIT 1",
        )
        .fetch_optional(store.pool())
        .await
        .unwrap()
    };
    let hash: [u8; 32] = match first().await {
        Some(hash) => hash.try_into().unwrap(),
        None => {
            artefact(
                store,
                &crate::executor::work_plan(&crate::executor::group(
                    "body",
                    "parallel",
                    &[crate::executor::task("t1")],
                )),
            )
            .await
        }
    };
    approved(store, &hash).await;
    hash
}

/// A work plan execution `execution` in `status`, of an individual with
/// [`EHR`] when `individual`, else of a group.
#[must_use]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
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
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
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
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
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

/// The event that creates `record`, the engine's own act at [`TIME`].
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn creation<R: ferrotask_engine::history::delta::Record>(record: &R) -> ExecutionEvent {
    ferrotask_engine::history::created(
        ferrotask_engine::history::Header::at(
            serde_json::from_value(json!({"_type": "Iso8601_date_time", "value": TIME})).unwrap(),
            ferrotask_engine::history::Attribution::system(),
        ),
        record,
    )
    .at(0)
}

/// The creation of the work plan execution `execution`, naming its EHR
/// when `individual`.
#[must_use]
pub(crate) fn created(execution: Uuid, individual: bool) -> ExecutionEvent {
    creation(&work_plan(execution, "planned", individual))
}

/// The creation of the task plan execution `plan` of `execution` in
/// `status`.
#[must_use]
pub(crate) fn plan_created(plan: Uuid, execution: Uuid, status: &str) -> ExecutionEvent {
    creation(&task_plan(plan, execution, status))
}

/// The creation of the task execution `task` of `t1` in `plan`, in `state`.
#[must_use]
pub(crate) fn item_created(task: Uuid, plan: Uuid, state: &str) -> ExecutionEvent {
    creation(&self::task(task, plan, state, false))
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
    let definition = definition(store).await;
    let deployment = deployed(store, &definition).await;
    let plan = plan_of(execution);
    let task = task_of(execution);
    let mut tx = store.pool().begin().await.unwrap();
    execution::create(
        &mut tx,
        &definition,
        &work_plan(execution, "planned", individual),
        pending([created(execution, individual)]),
        &deployment,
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
            events::status(0, execution, "active", None),
            plan_created(plan, execution, "active"),
            item_created(task, plan, state),
        ]),
        recording(key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// The deployment a work plan execution a case writes as a row names: the
/// first artefact the database holds, deployed once.
pub(crate) const DEPLOY: &str = "INSERT INTO deployment (deployment_id, version, artefact_hash, settings, set_by, journal_entry) \
     SELECT 'dddddddd-0000-4000-8000-0000000000d1', 1, content_hash, '{}', 'deployer', decode(repeat('dd', 32), 'hex') \
     FROM artefact ORDER BY content_hash LIMIT 1 ON CONFLICT DO NOTHING; ";

/// The columns of a work plan execution row that name its deployment.
pub(crate) const DEPLOYED_COLUMNS: &str = "deployment_id, deployment_version, data_category";

/// The values of [`DEPLOYED_COLUMNS`] for the deployment [`DEPLOY`] writes.
pub(crate) const DEPLOYED_VALUES: &str =
    "'dddddddd-0000-4000-8000-0000000000d1', 1, 'local|default'";
