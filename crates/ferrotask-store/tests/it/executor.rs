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

use ferrotask_engine::execution::{Act, Caller, Concept, Ending, Loaded, Source, Work};
use ferrotask_engine::group::discretionary::{AdditionRefusal, Performs, Requester};
use ferrotask_engine::lifecycle::Commits;
use ferrotask_engine::phase::{ActivateError, Create, CreateError, HandOffs, Supplied};
use ferrotask_store::decision::{self, DecisionError, NewRecord};
use ferrotask_store::erasure::{self, Erasure};
use ferrotask_store::execution::{self, Change, Write};
use ferrotask_store::executor::{self, Addition, ExecutorError, Replacing, Updating};
use ferrotask_store::halt::{self, Scope};
use ferrotask_store::history::{self, ArtefactKind};
use ferrotask_store::privacy::Journal;
use ferrotask_store::retention::purge;
use ferrotask_store::scope;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::timer::{self, NewTimer};
use ferrotask_store::transition::Recording;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::discretionary_item::DiscretionaryItem;
use openehr_proc::draft::proc_2_0::definition::group_ordering::GroupOrdering;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_identified::PartyIdentifiedData;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::journal_sink::{UNREAD, application};
use crate::records::{self, EHR};
use crate::support::{admitted, approve_setting, login_as, migrated, run, signed};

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
fn repeated(mut item: Value) -> Value {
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

fn ehr() -> HierObjectId {
    HierObjectId::new(EHR).unwrap()
}

fn subject() -> PartyProxy {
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
        data_category: "default",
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
async fn items(store: &Store, key: &SubjectKey) -> Vec<(String, Option<i32>, bool)> {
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
async fn kinds(store: &Store) -> Vec<String> {
    history::rows(store.pool(), EXECUTION)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.event_kind)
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
async fn complete_the_plan(store: &Store, key: &SubjectKey) {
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
        records::pending([crate::events::status(
            0,
            execution::uuid(&completed.uid).unwrap(),
            "completed",
            None,
        )]),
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
        vec!["WORK_PLAN_EXECUTION_CREATED_EVENT", "CONTEXT_EVENT"],
        kinds(&store).await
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

fn offer() -> DiscretionaryItem {
    serde_json::from_value(json!({
        "_type": "DISCRETIONARY_ITEM",
        "item": task("extra")
    }))
    .unwrap()
}

/// The group execution `body` of [`EXECUTION`].
async fn body(store: &Store, key: &SubjectKey) -> Uuid {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::GroupExecution(group) if group.item_id == "body" => {
                Some(execution::uuid(&group.uid).unwrap())
            }
            _ => None,
        })
        .unwrap()
}

/// The row version of the live scope of the group execution `group`.
async fn scope_version(store: &Store, group: Uuid) -> i64 {
    let mut conn = store.pool().acquire().await.unwrap();
    scope::live_of(&mut conn, EXECUTION, group)
        .await
        .unwrap()
        .unwrap()
        .row_version
}

async fn add(
    store: &Store,
    ordering: &GroupOrdering,
    key: &SubjectKey,
) -> Result<(), ExecutorError> {
    let group = body(store, key).await;
    let read = scope_version(store, group).await;
    add_at(store, ordering, key, read).await
}

/// Adds [`offer`] to the body of [`EXECUTION`] as of the scope row version
/// `read`.
async fn add_at(
    store: &Store,
    ordering: &GroupOrdering,
    key: &SubjectKey,
    read: i64,
) -> Result<(), ExecutorError> {
    let (caller, at, offer) = (nurse(), at(), offer());
    let group = body(store, key).await;
    executor::add_discretionary(
        store.pool(),
        Addition {
            group,
            ordering,
            offer: &offer,
            scope_version: read,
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
        recording(key),
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn a_discretionary_addition_is_stored_with_its_actor() {
    if !admitted("a_discretionary_addition_is_stored_with_its_actor") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let plan = work_plan(&group("body", "parallel", &[task("a")]));
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();

    let read = scope_version(&store, body(&store, &key).await).await;
    add_at(&store, &GroupOrdering::Parallel, &key, read)
        .await
        .unwrap();
    assert!(
        matches!(
            add_at(&store, &GroupOrdering::Parallel, &key, read).await,
            Err(ExecutorError::Scope(scope::ScopeError::Conflict { .. }))
        ),
        "a second addition from the same read of the group's scope is refused"
    );
    assert_eq!(
        vec![
            ("a".to_owned(), None, false),
            ("body".to_owned(), None, false),
            ("extra".to_owned(), None, true)
        ],
        items(&store, &key).await,
        "a parallel group reaches the added item at once, marked discretionary"
    );
    let rows = history::rows(store.pool(), EXECUTION).await.unwrap();
    let event = rows
        .iter()
        .filter_map(|row| history::decode(&row.event_kind, &row.body).ok().flatten())
        .find_map(|event| match event {
            ExecutionEvent::RecordEvent(event)
                if event
                    .change
                    .as_deref()
                    .is_some_and(|change| change.get("added_items").is_some()) =>
            {
                Some(event)
            }
            _ => None,
        })
        .expect("the addition is recorded");
    assert_eq!(
        json!(["extra"]),
        event.change.as_deref().unwrap()["added_items"]
    );
    assert_eq!(
        Some(nurse().actor),
        event.actor.map(|actor| *actor),
        "the event names the performer who added the item"
    );
    assert_eq!(
        "RECORD_EVENT",
        rows.last().unwrap().event_kind,
        "the added item's creation follows the addition"
    );
    let body = body(&store, &key).await;
    let mut conn = store.pool().acquire().await.unwrap();
    let group = execution::item(&mut conn, body, Some(&key)).await.unwrap();
    let ItemExecution::GroupExecution(group) = group.record else {
        panic!("the body is a group execution");
    };
    assert_eq!(Some(vec!["extra".to_owned()]), group.added_items);

    assert!(
        matches!(
            add(&store, &GroupOrdering::Parallel, &key).await,
            Err(ExecutorError::Addition(AdditionRefusal::LimitReached(1)))
        ),
        "an offer with no max_additions is added once"
    );
}

#[tokio::test]
async fn a_sequential_group_reaches_an_added_item_after_its_open_members() {
    if !admitted("a_sequential_group_reaches_an_added_item_after_its_open_members") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    add(&store, &GroupOrdering::Sequential, &key).await.unwrap();
    assert_eq!(
        vec![
            ("a".to_owned(), None, false),
            ("body".to_owned(), None, false)
        ],
        items(&store, &key).await,
        "the added item waits behind the open member (rule E2)"
    );
    assert_eq!(
        Some("STRUCTURE_EVENT"),
        kinds(&store).await.last().map(String::as_str)
    );
}

/// The `DEFINITION_ID` of the task definition `name`.
fn task_definition_id(name: &str) -> Value {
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
            "_type": "DV_CODED_TEXT",
            "value": priority,
            "defining_code": {
                "_type": "CODE_PHRASE",
                "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
                "code_string": priority
            }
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
async fn priorities(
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
            && let Some(change) = ferrotask_engine::history::change(&event)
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
    executor::add_discretionary(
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
            executor::retry(store.pool(), failed, read + 1, act.clone(), recording(&key)).await,
            Err(ExecutorError::Conflict { .. })
        ),
        "a retry at another row version is refused"
    );
    executor::retry(store.pool(), failed, read, act.clone(), recording(&key))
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
        Some("ITEM_EXECUTION_CREATED_EVENT"),
        kinds(&store).await.last().map(String::as_str),
        "both executions are in the history"
    );
    assert!(
        matches!(
            executor::retry(store.pool(), failed, read, act, recording(&key)).await,
            Err(ExecutorError::Retry(_))
        ),
        "an execution already retried is not retried again"
    );
}

/// The timers of [`EXECUTION`]: kind, due instant and the uid of the
/// record whose scope holds them, by due instant.
async fn timers(owner: &Store) -> Vec<(String, jiff::Timestamp, Uuid)> {
    let rows: Vec<(String, i64, Uuid)> = sqlx::query_as(
        "SELECT t.kind, (extract(epoch FROM t.due_at) * 1000000)::bigint, s.record_uid \
         FROM timer t JOIN scope s ON s.scope_id = t.scope_id \
         WHERE t.execution_id = $1 ORDER BY t.due_at",
    )
    .bind(EXECUTION)
    .fetch_all(owner.pool())
    .await
    .unwrap();
    rows.into_iter()
        .map(|(kind, micros, record)| {
            (
                kind,
                jiff::Timestamp::from_microsecond(micros).unwrap(),
                record,
            )
        })
        .collect()
}

#[tokio::test]
async fn activation_arms_each_reached_items_timers_and_an_overdue_one_fires_once() {
    if !admitted("activation_arms_each_reached_items_timers_and_an_overdue_one_fires_once") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let mut dose = task("dose");
    dose["start"] = json!({
        "_type": "START_SPEC",
        "events": [{"_type": "DURATION_EVENT", "duration": {"_type": "Iso8601_duration", "value": "PT30M"}}],
        "override": "prohibited",
        "confirmation": "none"
    });
    let mut review = task("review");
    review["timeout"] = json!({
        "_type": "TIMEOUT_SPEC",
        "after": {"_type": "Iso8601_duration", "value": "PT2H"},
        "outcome": "fail"
    });
    let plan = work_plan(&group("body", "parallel", &[dose, review]));
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();

    let (dose, review) = (
        task_uuid(&store, &key, "dose", 1).await,
        task_uuid(&store, &key, "review", 1).await,
    );
    let half_past: jiff::Timestamp = "2027-01-04T12:30:00Z".parse().unwrap();
    let two: jiff::Timestamp = "2027-01-04T14:00:00Z".parse().unwrap();
    assert_eq!(
        vec![
            ("start/0".to_owned(), half_past, dose),
            ("timeout".to_owned(), two, review),
        ],
        timers(&owner).await,
        "each timer is armed in the scope of the task that holds it"
    );
    let mut conn = store.pool().acquire().await.unwrap();
    let due_time = execution::items(&mut conn, EXECUTION, Some(&key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) if task.item_id == "review" => task.due_time,
            _ => None,
        })
        .expect("the timeout sets the due time");
    assert_eq!(two, due_time.value.parse::<jiff::Timestamp>().unwrap());
    drop(conn);

    // A restart at 18:00 finds both timers overdue: each fires once, in due order.
    let restart = timer::ClaimInstant::At("2027-01-04T18:00:00Z".parse().unwrap());
    let mut fired = Vec::new();
    for _ in 0..3 {
        let mut tx = store.pool().begin().await.unwrap();
        let Some(due) = timer::claim_due(&mut tx, "replica", restart).await.unwrap() else {
            break;
        };
        let firing = serde_json::value::to_raw_value(&json!({"kind": due.kind})).unwrap();
        timer::mark_fired(&mut tx, &due, &firing).await.unwrap();
        tx.commit().await.unwrap();
        fired.push((due.kind, due.due_at));
    }
    assert_eq!(
        vec![
            ("start/0".to_owned(), half_past),
            ("timeout".to_owned(), two)
        ],
        fired
    );
}

/// The task execution of item `item` with number `number`.
pub(crate) async fn task_uuid(store: &Store, key: &SubjectKey, item: &str, number: i32) -> Uuid {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task)
                if task.item_id == item && task.execution_number == number =>
            {
                Some(execution::uuid(&task.uid).unwrap())
            }
            _ => None,
        })
        .unwrap()
}

/// Arms a timer in the work plan scope of [`EXECUTION`], which its
/// creation opened.
pub(crate) async fn armed_scope(store: &Store) {
    let mut tx = store.pool().begin().await.unwrap();
    let work_plan = scope::live_of(&mut tx, EXECUTION, EXECUTION)
        .await
        .unwrap()
        .expect("the work plan scope is open")
        .id;
    timer::arm(
        &mut tx,
        &NewTimer {
            execution_id: EXECUTION,
            scope: work_plan,
            kind: "timeout",
            due_at: "2027-01-05T12:00:00Z".parse().unwrap(),
            rule: None,
            idempotency_key: "timeout",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// The live scopes and the armed timers of [`EXECUTION`].
pub(crate) async fn armed(owner: &Store) -> (i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM scope WHERE execution_id = $1 AND left_at_seq IS NULL), \
                (SELECT count(*) FROM timer WHERE execution_id = $1 AND disarmed_at IS NULL)",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn cancel_execution_ends_its_tasks_and_leaves_every_open_scope() {
    if !admitted("cancel_execution_ends_its_tasks_and_leaves_every_open_scope") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    armed_scope(&store).await;
    // NOTE: docs/architecture.md section 7.5: a scope per record: the work plan, its plan,
    // the plan's body group and the first task the sequential group reaches.
    assert_eq!((4, 1), armed(&owner).await);
    let (caller, at) = (nurse(), at());
    executor::end(
        store.pool(),
        EXECUTION,
        &Ending::Cancel,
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
    assert_eq!(
        ExecutionStatus::Cancelled,
        read_plan(&store, &key).await.record.status
    );
    assert_eq!(
        vec![("a".to_owned(), 1, "cancelled".to_owned(), false)],
        tasks(&store, &key).await,
        "a task nobody started is cancelled"
    );
    assert_eq!(
        (0, 0),
        armed(&owner).await,
        "every open scope is left and its timer disarmed"
    );
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
async fn abandon_execution_holds_a_persons_started_task() {
    if !admitted("abandon_execution_holds_a_persons_started_task") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    move_task(&store, &key, "a", "commence", "underway").await;
    armed_scope(&store).await;
    let (caller, at) = (nurse(), at());
    executor::end(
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
    assert_eq!(
        ExecutionStatus::Abandoned,
        read_plan(&store, &key).await.record.status
    );
    assert_eq!(
        vec![("a".to_owned(), 1, "underway".to_owned(), false)],
        tasks(&store, &key).await,
        "a person's started task stays underway under its hold"
    );
    let holds: Vec<(String, String)> =
        sqlx::query_as("SELECT hold_state, record ->> 'outcome' FROM hold WHERE execution_id = $1")
            .bind(EXECUTION)
            .fetch_all(owner.pool())
            .await
            .unwrap();
    assert_eq!(vec![("open".to_owned(), "abandon".to_owned())], holds);
    assert_eq!((0, 0), armed(&owner).await);
    assert!(
        matches!(
            executor::end(
                store.pool(),
                EXECUTION,
                &Ending::Cancel,
                &people,
                Act {
                    caller: &caller,
                    at: &at,
                    reason: None,
                },
                recording(&key),
            )
            .await,
            Err(ExecutorError::End(_))
        ),
        "an ended execution is not ended again"
    );
}

/// The content hash of the definition's newer version.

#[tokio::test]
async fn replace_execution_abandons_the_old_execution_for_one_on_the_newer_version() {
    if !admitted("replace_execution_abandons_the_old_execution_for_one_on_the_newer_version") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    run(
        &store,
        "INSERT INTO artefact (content_hash, kind, declared_id, version_label, canonical, authors, uploader, journal_entry) \
         VALUES (sha256('\\x7b7d'), 'tp', 'plan', '1.1.0', '\\x7b7d', ARRAY['author'], 'uploader', decode(repeat('ee', 32), 'hex')); \
         INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
         VALUES (sha256('\\x7b7d'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{}', decode(repeat('ee', 32), 'hex'), ARRAY[]::bytea[])"
            .to_owned(),
    )
    .await
    .unwrap();
    let key = crate::support::subject_key();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    move_task(&store, &key, "a", "commence", "underway").await;
    armed_scope(&store).await;
    let newer: DefinitionId = serde_json::from_value(json!({
        "_type": "DEFINITION_ID",
        "value": "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.1.0"
    }))
    .unwrap();
    let (caller, at) = (nurse(), at());
    let new = executor::replace(
        store.pool(),
        Replacing {
            execution: EXECUTION,
            definition: &newer,
            artefact: &crate::support::EMPTY_OBJECT,
            loaded: Loaded::Usable,
            concept: Concept::Same,
            manifest: None,
            modules: None,
            act: Act {
                caller: &caller,
                at: &at,
                reason: None,
            },
        },
        &people,
        recording(&key),
    )
    .await
    .unwrap();

    let old = read_plan(&store, &key).await.record;
    assert_eq!(ExecutionStatus::Abandoned, old.status);
    assert_eq!(Some(HierObjectId::from(new)), old.replaced_by);
    let mut conn = store.pool().acquire().await.unwrap();
    let replacement = execution::work_plan(&mut conn, new, Some(&key))
        .await
        .unwrap()
        .record;
    assert_eq!(ExecutionStatus::Planned, replacement.status);
    assert_eq!(Some(HierObjectId::from(EXECUTION)), replacement.replaces);
    assert_eq!(newer, replacement.definition);
    let holds: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM hold WHERE execution_id = $1 AND hold_state = 'open'",
    )
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        1, holds,
        "the underway task is offered back to its performer"
    );
    assert_eq!((0, 0), armed(&owner).await);
    for id in [EXECUTION, new] {
        history::verify(store.pool(), id).await.unwrap();
    }
}

#[tokio::test]
async fn update_execution_changes_a_planned_execution_and_is_refused_once_active() {
    if !admitted("update_execution_changes_a_planned_execution_and_is_refused_once_active") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    let (caller, at) = (nurse(), at());
    let origin = Iso8601DateTime {
        value: "2027-01-05T08:00:00Z".to_owned(),
    };
    let parameters = [Supplied {
        name: "target_volume".to_owned(),
        r#type: "Integer".to_owned(),
        value: json!(750),
    }];
    let updating = |timeline_origin: Iso8601DateTime| Updating {
        execution: EXECUTION,
        definition: &plan,
        parameters: &parameters,
        based_on: None,
        encounter: None,
        timeline_origin: Some(timeline_origin),
        act: Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
    };
    executor::update(store.pool(), updating(origin.clone()), recording(&key))
        .await
        .unwrap();
    assert_eq!(
        vec![
            "WORK_PLAN_EXECUTION_CREATED_EVENT",
            "CONTEXT_EVENT",
            "CONTEXT_EVENT",
            "EXECUTION_UPDATED_EVENT"
        ],
        kinds(&store).await,
        "the parameter as a CONTEXT_EVENT, the origin in one EXECUTION_UPDATED_EVENT (rule E28)"
    );
    assert_eq!(
        Some(Box::new(origin.clone())),
        read_plan(&store, &key).await.record.timeline_origin
    );
    let values = {
        let mut conn = store.pool().acquire().await.unwrap();
        execution::values(&mut conn, EXECUTION, Some(&key))
            .await
            .unwrap()
    };
    assert_eq!(Some(&json!(750)), values[0].value.as_deref());

    activate(&store, &plan, &key).await.unwrap();
    assert_eq!(
        Some(Box::new(origin.clone())),
        read_plan(&store, &key).await.record.timeline_origin,
        "activation keeps the origin set before it"
    );
    let before = kinds(&store).await.len();
    let later = Iso8601DateTime {
        value: "2027-01-06T08:00:00Z".to_owned(),
    };
    assert!(matches!(
        executor::update(store.pool(), updating(later), recording(&key)).await,
        Err(ExecutorError::Update(_))
    ));
    assert_eq!(
        before,
        kinds(&store).await.len(),
        "a refused update records nothing"
    );
    assert_eq!(
        Some(Box::new(origin)),
        read_plan(&store, &key).await.record.timeline_origin
    );
}

#[tokio::test]
async fn activation_evaluates_the_definitions_timeline_origin() {
    if !admitted("activation_evaluates_the_definitions_timeline_origin") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    let mut plan = serde_json::to_value(sequential()).unwrap();
    plan["context"].as_array_mut().unwrap().push(json!({
        "_type": "PARAMETER_VARIABLE",
        "name": "surgery",
        "type": "Iso8601_date_time",
        "patient_derived": false,
        "is_mandatory": true
    }));
    plan["timeline_origin"] = json!({
        "_type": "CONTEXT_EXPRESSION",
        "expression": "surgery",
        "type": "Iso8601_date_time"
    });
    let plan: WorkPlan = serde_json::from_value(plan).unwrap();
    let surgery = Supplied {
        name: "surgery".to_owned(),
        r#type: "Iso8601_date_time".to_owned(),
        value: json!("2027-01-05T08:00:00Z"),
    };
    create_with(&store, &plan, &key, &[volume(), surgery])
        .await
        .unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let record = read_plan(&store, &key).await.record;
    assert_eq!(
        Some("2027-01-05T09:00:00+01:00"),
        record
            .timeline_origin
            .as_deref()
            .map(|origin| origin.value.as_str()),
        "the definition's origin, in the execution's zone"
    );
    assert_ne!(record.activation_time, record.timeline_origin);
}

/// The `uid` of the evaluation result [`EXECUTION`]'s `screen_result`
/// holds, the id of its decision record.
const RESULT: Uuid = Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_0f0d);

/// Sets `screen_result` of [`EXECUTION`] to the `HIER_OBJECT_ID` of
/// [`RESULT`], as a decision call's `result_variable` receives it.
async fn hold_result(store: &Store, key: &SubjectKey) {
    let value = ContextValue {
        uid: format!("6f1c2d3e-0000-4000-8000-000000000001::screen_result")
            .parse()
            .unwrap(),
        work_plan_execution: EXECUTION.into(),
        variable: "screen_result".to_owned(),
        scope: None,
        state: ValueState::Present,
        value: Some(Box::new(
            json!({"_type": "HIER_OBJECT_ID", "value": RESULT.to_string()}),
        )),
        as_of: at(),
        source: None,
    };
    let mut tx = store.pool().begin().await.unwrap();
    execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            values: vec![&value],
            ..Change::default()
        },
        records::pending([crate::events::context(0, "screen_result")]),
        recording(key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// Whether the decision record [`RESULT`] is past its retention.
async fn result_expired(owner: &Store) -> bool {
    sqlx::query_scalar("SELECT history_expired(h) FROM history h WHERE instance_id = $1")
        .bind(RESULT)
        .fetch_one(owner.pool())
        .await
        .unwrap()
}

/// Signs an anchor over the decision record [`RESULT`], as `signer`.
async fn anchor_result(signer: &Store) -> Result<(), sqlx::Error> {
    run(
        signer,
        format!(
            "INSERT INTO history_anchor (instance_id, first_seq, last_seq, head_hash, key_id, \
             signature, signature_algorithm, hash_algorithm) \
             SELECT instance_id, 1, 1, chain_hash, {}, {}, 'openpgp-v6-id30', 'sha-256' \
             FROM history WHERE instance_id = '{RESULT}'",
            signed().key_id(),
            signed().signature()
        ),
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn a_result_a_running_execution_holds_is_kept_past_its_period_until_the_execution_ends() {
    if !admitted(
        "a_result_a_running_execution_holds_is_kept_past_its_period_until_the_execution_ends",
    ) {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let signer = login_as(&postgres, &owner, "ferrotask_signer").await;
    let retention = login_as(&postgres, &owner, "ferrotask_retention").await;
    let key = crate::support::subject_key();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    decision::write(
        &mut tx,
        &key,
        &NewRecord {
            uid: RESULT,
            artefact_kind: ArtefactKind::Cds,
            data_category: "default",
            body: b"{}",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    hold_result(&store, &key).await;
    let named: Vec<(String, Option<Uuid>)> =
        sqlx::query_as("SELECT variable, names_uid FROM context_value ORDER BY variable")
            .fetch_all(owner.pool())
            .await
            .unwrap();
    assert_eq!(
        vec![
            ("screen_result".to_owned(), Some(RESULT)),
            ("target_volume".to_owned(), None)
        ],
        named,
        "only the HIER_OBJECT_ID value names a uid"
    );
    approve_setting(&owner, "retention", r#"{"default_days":0}"#).await;

    assert!(
        !result_expired(&owner).await,
        "a running execution holds the result (CDS 3.0.0 draft, The evaluation service)"
    );
    assert!(
        anchor_result(&signer).await.is_err(),
        "a held record is not anchored"
    );
    purge(retention.pool()).await.unwrap();
    assert!(decision::read(store.pool(), &key, RESULT).await.is_ok());

    let (caller, at) = (nurse(), at());
    executor::end(
        store.pool(),
        EXECUTION,
        &Ending::Cancel,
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
    assert!(
        result_expired(&owner).await,
        "an ended execution holds nothing"
    );
    anchor_result(&signer).await.unwrap();
    purge(retention.pool()).await.unwrap();
    assert!(matches!(
        decision::read(store.pool(), &key, RESULT).await,
        Err(DecisionError::Unknown)
    ));
}

#[tokio::test]
async fn an_erasure_shreds_a_held_result_and_ends_the_execution_that_holds_it() {
    if !admitted("an_erasure_shreds_a_held_result_and_ends_the_execution_that_holds_it") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let privacy = login_as(&postgres, &owner, "ferrotask_privacy").await;
    let lookup = LookupKeys::new(vec![LookupKey::new("lookup-1", &[0x6c; 32]).unwrap()]).unwrap();
    let key = subject::key_for(
        store.pool(),
        EHR,
        &lookup,
        &Kek::new("kek-1", &[0x4b; 32]).unwrap(),
    )
    .await
    .unwrap();
    let plan = sequential();
    create(&store, &plan, &key).await.unwrap();
    activate(&store, &plan, &key).await.unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    decision::write(
        &mut tx,
        &key,
        &NewRecord {
            uid: RESULT,
            artefact_kind: ArtefactKind::Cds,
            data_category: "default",
            body: b"{}",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    hold_result(&store, &key).await;
    // A group-subject execution, sealed under no subject's key, holds the
    // same result.
    let definition = records::definition(&store).await;
    run(
        &owner,
        format!(
            "INSERT INTO work_plan_execution (execution_id, artefact_hash, subject_kind, status, \
             record) VALUES ('{GROUP}', {}, 'group', 'active', '{{}}'); \
             INSERT INTO context_value (execution_id, variable, value_state, record, names_uid) \
             VALUES ('{GROUP}', 'screen_result', 'present', '{{}}', '{RESULT}')",
            crate::support::bytea(&definition)
        ),
    )
    .await
    .unwrap();
    approve_setting(&owner, "retention", r#"{"default_days":0}"#).await;
    assert!(
        !result_expired(&owner).await,
        "the running execution holds it"
    );

    let erased = erasure::erase_ehr(
        privacy.pool(),
        EHR,
        &lookup,
        Journal {
            signer: crate::journal_sink::privacy(),
            view: UNREAD,
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(erased, Erasure::Erased { .. }),
        "a hold delays no erasure"
    );
    let (keys, values, status): (i64, i64, String) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM subject_key k \
                 JOIN history h ON h.key_id = k.key_id WHERE h.instance_id = $1), \
                (SELECT count(*) FROM context_value WHERE execution_id = $2), \
                (SELECT status FROM work_plan_execution WHERE execution_id = $2)",
    )
    .bind(RESULT)
    .bind(EXECUTION)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        (0, 0, "abandoned".to_owned()),
        (keys, values, status),
        "the record's key is destroyed, the holding value deleted and its execution abandoned"
    );
    let group: (String, Option<Uuid>) = sqlx::query_as(
        "SELECT e.status, v.names_uid FROM work_plan_execution e \
         JOIN context_value v ON v.execution_id = e.execution_id WHERE e.execution_id = $1",
    )
    .bind(GROUP)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(
        ("active".to_owned(), None),
        group,
        "the group execution runs on and no longer names the erased subject's result"
    );
    assert!(
        result_expired(&owner).await,
        "nothing holds the shredded record, so its normal period applies"
    );
}

/// A group-subject execution beside [`EXECUTION`].
const GROUP: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0f0e);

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
fn entry() -> openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef {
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
async fn stored_task(store: &Store, key: &SubjectKey, item: &str) -> TaskExecution {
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
async fn last_transition(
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
pub(crate) async fn available(store: &Store, key: &SubjectKey, item: &str) -> executor::TaskRead {
    let read = executor::read_task(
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
    executor::transition(
        store.pool(),
        &FixtureCdr::default(),
        executor::Transitioning {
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

    let read = executor::read_task(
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
    executor::end(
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
    let read = executor::read_task(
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
        Some("STRUCTURE_EVENT"),
        kinds(&store).await.last().map(String::as_str),
        "the hold's release follows the move"
    );
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

/// Stores an approved artefact declaring the complete identifier
/// `declared_id`, with `canonical` bytes, under their SHA-256.
async fn declared(store: &Store, declared_id: &str, version: &str, canonical: &str) {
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
        "'\\x7b7e'",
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
        let outcome = executor::replace(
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
