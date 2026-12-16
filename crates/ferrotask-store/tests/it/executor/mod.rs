// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The executor's phases over the store (PROC 2.0.0 draft, "Phases"):
//! creation with its parameter values, activation that reaches only what
//! execution reaches (rule E2), termination by the aggregate of the
//! top-level plans, a halted definition refused, and a discretionary item
//! added with its actor.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::execution::{Act, Caller, Loaded, Source, Work};
use ferrotask_engine::group::discretionary::{Performs, Requester};
use ferrotask_engine::lifecycle::Commits;
use ferrotask_engine::phase::{ActivateError, Create, CreateError, HandOffs, Supplied};
use ferrotask_store::execution::{self, Change, Write};
use ferrotask_store::executor::addition::Addition;
use ferrotask_store::executor::{self, ExecutorError};
use ferrotask_store::halt::{self, Scope};
use ferrotask_store::history::{self};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_store::transition::Recording;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::discretionary_item::DiscretionaryItem;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::journal_sink::{UNREAD, application};
use crate::records::{self, EHR};
use crate::support::{admitted, login_as, migrated, run};

mod discretionary;
mod operations;
pub(crate) mod performing;
mod results;
pub(crate) mod timers;

use discretionary::{body, scope_version};
use timers::task_uuid;

pub(crate) const EXECUTION: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0f01);

pub(crate) fn at() -> Iso8601DateTime {
    Iso8601DateTime {
        value: "2027-01-04T12:00:00Z".to_owned(),
    }
}

pub(crate) fn nurse() -> Caller {
    Caller {
        source: Source::Performer,
        actor: PartyProxy::PartyIdentified(
            PartyIdentifiedData {
                external_ref: None,
                name: Some("nurse-a".to_owned()),
                identifiers: None,
            }
            .into(),
        ),
    }
}

pub(crate) fn task(id: &str) -> Value {
    json!({
        "_type": "PERFORMABLE_TASK",
        "id": id,
        "archetype_node_id": "id9",
        "name": {"_type": "DV_TEXT", "value": id},
        "required": true
    })
}

pub(crate) fn group(id: &str, ordering: &str, members: &[Value]) -> Value {
    json!({
        "_type": "TASK_GROUP",
        "id": id,
        "archetype_node_id": "id8",
        "name": {"_type": "DV_TEXT", "value": id},
        "required": true,
        "ordering": ordering,
        "join": "all",
        "members": members
    })
}

/// A 90-day, four-times-daily repeat of `item`.
pub(super) fn repeated(mut item: Value) -> Value {
    item["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "max_count": 360,
        "period": {"_type": "Iso8601_duration", "value": "PT6H"},
        "parallel": false,
        "instance_is_focus": false
    });
    item
}

/// A work plan of one plan with `body`, with a mandatory parameter.
pub(crate) fn work_plan(body: &Value) -> WorkPlan {
    serde_json::from_value(json!({
        "_type": "WORK_PLAN",
        "definition_id": {
            "_type": "DEFINITION_ID",
            "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0"
        },
        "name": {"_type": "DV_TEXT", "value": "Fluids"},
        "archetype_node_id": "id1",
        "original_language": {
            "_type": "Terminology_code",
            "terminology_id": "ISO_639-1",
            "code_string": "en"
        },
        "subject_kind": "individual",
        "context": [{
            "_type": "PARAMETER_VARIABLE",
            "name": "target_volume",
            "type": "Integer",
            "patient_derived": false,
            "is_mandatory": true
        }],
        "plans": [{
            "_type": "TASK_PLAN",
            "id": "p1",
            "archetype_node_id": "id2",
            "name": {"_type": "DV_TEXT", "value": "plan"},
            "body": body
        }]
    }))
    .unwrap()
}

pub(crate) fn sequential() -> WorkPlan {
    work_plan(&group(
        "body",
        "sequential",
        &[task("a"), task("b"), task("c")],
    ))
}

pub(super) fn ehr() -> HierObjectId {
    HierObjectId::new(EHR).unwrap()
}

pub(super) fn subject() -> PartyProxy {
    PartyProxy::PartySelf(PartySelf { external_ref: None })
}

pub(crate) fn volume() -> Supplied {
    Supplied {
        name: "target_volume".to_owned(),
        r#type: "Integer".to_owned(),
        value: json!(500),
    }
}

pub(crate) fn recording(key: &SubjectKey) -> Recording<'_> {
    Recording {
        subject: Some(key),
        service: Some(crate::support::SERVICE),
        keyring: None,
    }
}

/// Creates [`EXECUTION`] of `plan` for the subject of `key`.
pub(crate) async fn create(
    store: &Store,
    plan: &WorkPlan,
    key: &SubjectKey,
) -> Result<history::Head, ExecutorError> {
    create_with(store, plan, key, &[volume()]).await
}

/// Creates [`EXECUTION`] of `plan` for `key`'s subject with `parameters`.
pub(crate) async fn create_with(
    store: &Store,
    plan: &WorkPlan,
    key: &SubjectKey,
    parameters: &[Supplied],
) -> Result<history::Head, ExecutorError> {
    let hash = hex::encode(records::definition_of(store, plan).await);
    let (caller, at, subject) = (nurse(), at(), subject());
    executor::create(
        store.pool(),
        &Create {
            definition: plan,
            content_hash: &hash,
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Individual,
            subject: &subject,
            ehr_id: Some(ehr()),
            time_zone: "Europe/Amsterdam",
            encounter: None,
            based_on: None,
            part_of: None,
            parameters,
            uid: EXECUTION.into(),
            history_head: Uuid::nil().into(),
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        &records::deployed_hex(store, &hash).await,
        recording(key),
    )
    .await
}

pub(crate) async fn activate(
    store: &Store,
    plan: &WorkPlan,
    key: &SubjectKey,
) -> Result<(), ExecutorError> {
    let (caller, at) = (nurse(), at());
    executor::activate(
        store.pool(),
        &FixtureCdr::default(),
        EXECUTION,
        None,
        plan,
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

/// The item executions of [`EXECUTION`] by item id, iteration and
/// whether a performer added them.
pub(super) async fn items(store: &Store, key: &SubjectKey) -> Vec<(String, Option<i32>, bool)> {
    let mut conn = store.pool().acquire().await.unwrap();
    let mut items: Vec<_> = execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .map(|stored| match stored.record {
            ItemExecution::GroupExecution(group) => {
                (group.item_id, group.iteration, group.discretionary)
            }
            ItemExecution::TaskExecution(task) => {
                (task.item_id, task.iteration, task.discretionary)
            }
        })
        .collect();
    items.sort();
    items
}

/// The event kinds of [`EXECUTION`]'s history, in order.
pub(super) async fn kinds(store: &Store, key: &SubjectKey) -> Vec<String> {
    history::rows(store.pool(), EXECUTION)
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            let body = match &row.seal_algorithm {
                Some(algorithm) => key
                    .open(history::BODY_COLUMN, algorithm, &row.body)
                    .unwrap()
                    .to_vec(),
                None => row.body.clone(),
            };
            let event = history::decode(&row.event_kind, &body).unwrap().unwrap();
            match ferrotask_engine::history::read::change(&event)
                .and_then(|change| change.get("_type"))
                .and_then(Value::as_str)
            {
                Some(record) => format!("{} {record}", row.event_kind),
                None => row.event_kind,
            }
        })
        .collect()
}

/// Reads [`EXECUTION`] on a connection of its own.
pub(crate) async fn read_plan(
    store: &Store,
    key: &SubjectKey,
) -> execution::Stored<
    openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution,
> {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::work_plan(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
}

/// Stores the plan execution of [`EXECUTION`] as completed, the aggregate
/// state change the group rules make.
pub(super) async fn complete_the_plan(store: &Store, key: &SubjectKey) {
    let mut tx = store.pool().begin().await.unwrap();
    let plan_record = execution::plans(&mut tx, EXECUTION).await.unwrap();
    let mut completed = plan_record[0].record.clone();
    completed.status = ExecutionStatus::Completed;
    execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            plans: vec![Write::Changed {
                record: &completed,
                row_version: plan_record[0].row_version,
            }],
            ..Change::default()
        },
        vec![
            ferrotask_engine::history::changed(
                ferrotask_engine::history::Header::at(
                    serde_json::from_value(
                        json!({"_type": "Iso8601_date_time", "value": crate::events::TIME}),
                    )
                    .unwrap(),
                    ferrotask_engine::history::Attribution::system(),
                ),
                &plan_record[0].record,
                &completed,
            )
            .unwrap(),
        ],
        recording(key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn activation_at_another_row_version_is_refused_and_changes_nothing() {
    if !admitted("activation_at_another_row_version_is_refused_and_changes_nothing") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    let before = read_plan(&store, &key).await;
    let (caller, at) = (nurse(), at());
    let stale = before.row_version.checked_add(1).unwrap();
    let refused = executor::activate(
        store.pool(),
        &FixtureCdr::default(),
        EXECUTION,
        Some(stale),
        &plan,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(&key),
    )
    .await;
    assert!(
        matches!(refused, Err(ExecutorError::Conflict { expected }) if expected == stale),
        "{refused:?}"
    );
    let after = read_plan(&store, &key).await;
    assert_eq!(ExecutionStatus::Planned, after.record.status);
    assert_eq!(before.row_version, after.row_version);
    executor::activate(
        store.pool(),
        &FixtureCdr::default(),
        EXECUTION,
        Some(before.row_version),
        &plan,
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
        ExecutionStatus::Active,
        read_plan(&store, &key).await.record.status
    );
}

#[tokio::test]
async fn create_activate_and_terminate_each_store_their_records_and_events() {
    if !admitted("create_activate_and_terminate_each_store_their_records_and_events") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let plan = sequential();

    create(&store, &plan, &key).await.unwrap();
    assert_eq!(
        vec![
            "RECORD_EVENT WORK_PLAN_EXECUTION",
            "RECORD_EVENT CONTEXT_VALUE"
        ],
        kinds(&store, &key).await
    );
    let values = {
        let mut conn = store.pool().acquire().await.unwrap();
        execution::values(&mut conn, EXECUTION, Some(&key))
            .await
            .unwrap()
    };
    assert_eq!(1, values.len());
    assert_eq!(Some(&json!(500)), values[0].value.as_deref());
    let stored = read_plan(&store, &key).await;
    assert_eq!(ExecutionStatus::Planned, stored.record.status);
    assert_eq!(
        (None, None),
        (stored.record.manifest, stored.record.modules),
        "the execution names what it resolved and copies nothing (rule E1)"
    );
    assert!(
        items(&store, &key).await.is_empty(),
        "nothing is reached before activation"
    );

    activate(&store, &plan, &key).await.unwrap();
    assert_eq!(
        vec![
            ("a".to_owned(), None, false),
            ("body".to_owned(), None, false)
        ],
        items(&store, &key).await,
        "a sequential group of three holds one task execution after activation (rule E2)"
    );
    let stored = read_plan(&store, &key).await;
    assert_eq!(ExecutionStatus::Active, stored.record.status);
    assert!(stored.record.activation_time.is_some());
    assert!(matches!(
        activate(&store, &plan, &key).await,
        Err(ExecutorError::Activate(ActivateError::NotPlanned(_)))
    ));

    let at = at();
    assert_eq!(
        None,
        executor::terminate(
            store.pool(),
            EXECUTION,
            HandOffs::Closed,
            &at,
            recording(&key)
        )
        .await
        .unwrap(),
        "an execution with an open plan runs on"
    );
    complete_the_plan(&store, &key).await;
    assert_eq!(
        Some(ExecutionStatus::Completed),
        executor::terminate(
            store.pool(),
            EXECUTION,
            HandOffs::Closed,
            &at,
            recording(&key)
        )
        .await
        .unwrap()
    );
    let stored = read_plan(&store, &key).await;
    assert_eq!(ExecutionStatus::Completed, stored.record.status);
    assert!(stored.record.termination_time.is_some());
    let ended: bool = sqlx::query_scalar(
        "SELECT ends_execution FROM history_segment WHERE instance_id = $1 AND last_seq IS NOT NULL",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert!(ended, "the termination closes the history's segment");
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
async fn a_repeat_is_reached_one_iteration_at_a_time() {
    if !admitted("a_repeat_is_reached_one_iteration_at_a_time") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let plan = work_plan(&group("body", "parallel", &[repeated(task("obs"))]));
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    assert_eq!(
        vec![
            ("body".to_owned(), None, false),
            ("obs".to_owned(), Some(1), false)
        ],
        items(&store, &key).await,
        "a 90-day four-times-daily repeat holds its first iteration only (rule E2)"
    );
}

#[tokio::test]
async fn a_parallel_repeat_is_stored_with_every_instance_and_its_bound_element() {
    if !admitted("a_parallel_repeat_is_stored_with_every_instance_and_its_bound_element") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let mut obs = task("obs");
    obs["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "parallel": true,
        "instances": {"_type": "CONTEXT_EXPRESSION", "expression": "sites", "type": "List<String>"},
        "instance_variable": "site",
        "instance_is_focus": false
    });
    let mut definition =
        serde_json::to_value(work_plan(&group("body", "parallel", &[obs]))).unwrap();
    let context = definition["context"].as_array_mut().unwrap();
    context.push(
        json!({"_type": "PARAMETER_VARIABLE", "name": "sites", "type": "List<String>",
        "patient_derived": false, "is_mandatory": true}),
    );
    context.push(
        json!({"_type": "LOCAL_VARIABLE", "name": "site", "type": "String",
        "patient_derived": false}),
    );
    let plan: WorkPlan = serde_json::from_value(definition).unwrap();
    let sites = Supplied {
        name: "sites".to_owned(),
        r#type: "List<String>".to_owned(),
        value: json!(["left arm", "right arm", "left leg"]),
    };
    create_with(&store, &plan, &key, &[volume(), sites])
        .await
        .unwrap();
    activate(&store, &plan, &key).await.unwrap();
    assert_eq!(
        vec![
            ("body".to_owned(), None, false),
            ("obs".to_owned(), Some(1), false),
            ("obs".to_owned(), Some(2), false),
            ("obs".to_owned(), Some(3), false)
        ],
        items(&store, &key).await,
        "a parallel repeat creates every instance when reached (rule E14)"
    );
    let mut conn = store.pool().acquire().await.unwrap();
    let mut bound: Vec<Value> = execution::values(&mut conn, EXECUTION, Some(&key))
        .await
        .unwrap()
        .into_iter()
        .filter(|value| value.variable == "site")
        .map(|value| {
            assert!(value.scope.is_some(), "an instance's value is scoped to it");
            *value.value.unwrap()
        })
        .collect();
    bound.sort_by_key(ToString::to_string);
    assert_eq!(
        vec![json!("left arm"), json!("left leg"), json!("right arm")],
        bound
    );
}

#[tokio::test]
async fn a_halted_definition_is_neither_created_nor_activated() {
    if !admitted("a_halted_definition_is_neither_created_nor_activated") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    halt::set(
        &mut tx,
        application(),
        UNREAD,
        halt::Change {
            scope: Scope::Artefact(records::definition(&store).await),
            halted: true,
            set_by: "approver-1",
            reason: "recall",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    assert!(matches!(
        activate(&store, &plan, &key).await,
        Err(ExecutorError::Activate(ActivateError::Halted(_)))
    ));
    let refused = create(&store, &plan, &key).await;
    assert!(
        matches!(refused, Err(ExecutorError::Create(CreateError::Halted(_)))),
        "{refused:?}"
    );
    let mut conn = store.pool().acquire().await.unwrap();
    assert_eq!(
        ExecutionStatus::Planned,
        execution::work_plan(&mut conn, EXECUTION, Some(&key))
            .await
            .unwrap()
            .record
            .status,
        "a refused activation leaves the execution planned"
    );
}

/// The `DEFINITION_ID` of the task definition `name`.
pub(super) fn task_definition_id(name: &str) -> Value {
    json!({
        "_type": "DEFINITION_ID",
        "value": format!("org.example.ward::openEHR-PROC-TASK_DEFINITION.{name}.v1.0.0")
    })
}

/// Stores the task definition `name` with the priority code `priority`
/// as a Task Planning artefact, under the SHA-256 of its canonical bytes.
pub(crate) async fn task_definition(store: &Store, name: &str, priority: &str) {
    let definition = json!({
        "_type": "TASK_DEFINITION",
        "definition_id": task_definition_id(name),
        "name": {"_type": "DV_TEXT", "value": name},
        "archetype_node_id": "id1",
        "original_language": {"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"},
        "task_kind": "performable",
        "priority": {
            "_type": "CONTEXT_EXPRESSION",
            "expression": format!("[openehr::{priority}]")
        }
    });
    let canonical = hex::encode(serde_json::to_vec(&definition).unwrap());
    let declared = task_definition_id(name)["value"]
        .as_str()
        .unwrap()
        .to_owned();
    run(
        store,
        format!(
            "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
             VALUES (sha256(decode('{canonical}', 'hex')), 'tp', '{declared}', '1.0.0', decode('{canonical}', 'hex'), ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex'))"
        ),
    )
    .await
    .unwrap();
}

/// A task `id` that refines the task definition `name`.
pub(crate) fn refining(id: &str, name: &str) -> Value {
    let mut item = task(id);
    item["definition_ref"] = task_definition_id(name);
    item
}

/// The `priority` code of each task execution of [`EXECUTION`] by item id,
/// and of each `ITEM_EXECUTION_CREATED_EVENT` of a task, opened with `key`.
pub(super) async fn priorities(
    store: &Store,
    key: &SubjectKey,
) -> (Vec<(String, Option<String>)>, Vec<(String, Option<String>)>) {
    let code = |priority: Option<
        Box<openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode>,
    >| { priority.map(|priority| priority.code_string) };
    let mut conn = store.pool().acquire().await.unwrap();
    let mut tasks: Vec<_> = execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) => Some((task.item_id, code(task.priority))),
            ItemExecution::GroupExecution(_) => None,
        })
        .collect();
    tasks.sort();
    let mut created = Vec::new();
    for row in history::rows(store.pool(), EXECUTION).await.unwrap() {
        let body = match &row.seal_algorithm {
            Some(algorithm) => key
                .open(history::BODY_COLUMN, algorithm, &row.body)
                .unwrap()
                .to_vec(),
            None => row.body.clone(),
        };
        if let Some(event) = history::decode(&row.event_kind, &body).unwrap()
            && let Some(change) = ferrotask_engine::history::read::change(&event)
            && change.get("_type") == Some(&json!("TASK_EXECUTION"))
            && change.contains_key("uid")
        {
            created.push((
                change["item_id"].as_str().unwrap().to_owned(),
                code(
                    change.get("priority").map(|priority| {
                        Box::new(serde_json::from_value(priority.clone()).unwrap())
                    }),
                ),
            ));
        }
    }
    created.sort();
    (tasks, created)
}

#[tokio::test]
async fn a_reached_task_takes_the_priority_of_the_task_definition_it_refines() {
    if !admitted("a_reached_task_takes_the_priority_of_the_task_definition_it_refines") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    task_definition(&store, "urgent_check", "urgent").await;
    task_definition(&store, "stat_check", "stat").await;
    let key = crate::support::subject_key();
    let plan = work_plan(&group(
        "body",
        "parallel",
        &[refining("checked", "urgent_check"), task("bare")],
    ));
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let (caller, at) = (nurse(), at());
    let offer: DiscretionaryItem = serde_json::from_value(json!({
        "_type": "DISCRETIONARY_ITEM",
        "item": refining("extra", "stat_check")
    }))
    .unwrap();
    let group = body(&store, &key).await;
    executor::addition::add_discretionary(
        store.pool(),
        Addition {
            group,
            ordering: &GroupOrdering::Parallel,
            offer: &offer,
            scope_version: scope_version(&store, group).await,
            requester: Requester {
                roles: &[],
                performs_group: Performs::Group,
            },
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        recording(&key),
    )
    .await
    .unwrap();
    let expected = vec![
        ("bare".to_owned(), None),
        ("checked".to_owned(), Some("urgent".to_owned())),
        ("extra".to_owned(), Some("stat".to_owned())),
    ];
    let (tasks, created) = priorities(&store, &key).await;
    assert_eq!(
        expected, tasks,
        "a task with no priority of its own takes its definition's, at activation and on an addition"
    );
    assert_eq!(expected, created, "each creation event carries it");
}

/// Moves the task execution of item `item` from `from` by `verb` to `to`,
/// as the transition table would.
pub(crate) async fn move_task(store: &Store, key: &SubjectKey, item: &str, verb: &str, to: &str) {
    let mut tx = store.pool().begin().await.unwrap();
    let stored = execution::items(&mut tx, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find(|stored| {
            matches!(&stored.record, ItemExecution::TaskExecution(task) if task.item_id == item)
        })
        .unwrap();
    let ItemExecution::TaskExecution(mut task) = stored.record else {
        panic!("found as a task execution")
    };
    task.state = serde_json::from_value(json!(to)).unwrap();
    let id = execution::uuid(&task.uid).unwrap();
    let record = ItemExecution::TaskExecution(task);
    execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            items: vec![Write::Changed {
                record: &record,
                row_version: stored.row_version,
            }],
            ..Change::default()
        },
        records::pending([crate::events::moved(0, id, verb, to)]),
        recording(key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// The task executions of [`EXECUTION`] by item id, number, state and the
/// execution each retries.
pub(crate) async fn tasks(store: &Store, key: &SubjectKey) -> Vec<(String, i32, String, bool)> {
    let mut conn = store.pool().acquire().await.unwrap();
    let mut tasks: Vec<_> = execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) => Some((
                task.item_id,
                task.execution_number,
                task.state.as_str().to_owned(),
                task.retry_of.is_some(),
            )),
            ItemExecution::GroupExecution(_) => None,
        })
        .collect();
    tasks.sort();
    tasks
}

/// A person does every task, and none commits to an EHR.
pub(crate) fn people(_: &TaskExecution) -> (Work, Commits) {
    (Work::Person, Commits::NotToEhr)
}

#[tokio::test]
async fn a_retry_creates_a_new_execution_beside_the_terminal_one() {
    if !admitted("a_retry_creates_a_new_execution_beside_the_terminal_one") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    move_task(&store, &key, "a", "fail", "failed").await;
    let failed = task_uuid(&store, &key, "a", 1).await;
    let read = {
        let mut conn = store.pool().acquire().await.unwrap();
        execution::item(&mut conn, failed, Some(&key))
            .await
            .unwrap()
            .row_version
    };
    let (caller, at) = (nurse(), at());
    let act = Act {
        caller: &caller,
        at: &at,
        reason: None,
    };
    assert!(
        matches!(
            executor::ending::retry(store.pool(), failed, read + 1, act.clone(), recording(&key))
                .await,
            Err(ExecutorError::Conflict { .. })
        ),
        "a retry at another row version is refused"
    );
    executor::ending::retry(store.pool(), failed, read, act.clone(), recording(&key))
        .await
        .unwrap();
    assert_eq!(
        vec![
            ("a".to_owned(), 1, "failed".to_owned(), false),
            ("a".to_owned(), 2, "planned".to_owned(), true)
        ],
        tasks(&store, &key).await,
        "the old execution keeps its state and the retry is the next number (rule E5)"
    );
    assert_eq!(
        Some("RECORD_EVENT TASK_EXECUTION"),
        kinds(&store, &key).await.last().map(String::as_str),
        "both executions are in the history"
    );
    assert!(
        matches!(
            executor::ending::retry(store.pool(), failed, read, act, recording(&key)).await,
            Err(ExecutorError::Retry(_))
        ),
        "an execution already retried is not retried again"
    );
}
