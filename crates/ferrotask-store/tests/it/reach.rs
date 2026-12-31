// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A reach after a move, through the store, resolves what only the CDR
//! resolves, as activation does: the focus of the next member of a
//! sequential group or of a repeat's next iteration, failing a task whose
//! patient's EHR does not resolve, and the instances of a parallel repeat
//! reached as the next member (PROC 2.0.0 draft, "Group subjects" and
//! `REPEAT_SPEC` Iterations). Each case says it skipped and returns at once
//! without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use std::path::Path;

use ferrotask_engine::execution::{Act, Loaded};
use ferrotask_engine::phase::{Create, Supplied};
use ferrotask_store::execution;
use ferrotask_store::executor::task::Transitioning;
use ferrotask_store::executor::{self, ExecutorError};
use ferrotask_store::history;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_testkit::cdr::FixtureCdr;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::executor::timers::task_uuid;
use crate::executor::{EXECUTION, at, group, nurse, recording, task, work_plan};
use crate::records;
use crate::support::{admitted, login_as, migrated};

/// The EHR the fixture CDR holds for `synthetic-subject-1`.
const HELD_IN: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

/// The fixture CDR, which resolves `synthetic-subject-1` to [`HELD_IN`]
/// and no EHR for `synthetic-subject-9`.
fn cdr() -> FixtureCdr {
    FixtureCdr::from_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ferrotask-testkit/fixtures/cdr"),
    )
    .unwrap()
}

/// Task `id` whose focus is the plan's `patient`.
fn focused(id: &str) -> Value {
    let mut item = task(id);
    item["focus"] =
        json!({"_type": "CONTEXT_EXPRESSION", "expression": "patient", "type": "PARTY_REF"});
    item
}

/// A group-subject work plan of `body`, with a mandatory `patient`.
fn round(body: &Value) -> WorkPlan {
    let mut definition = serde_json::to_value(work_plan(body)).unwrap();
    definition["subject_kind"] = json!("group");
    definition["context"].as_array_mut().unwrap().push(json!({
        "_type": "PARAMETER_VARIABLE", "name": "patient", "type": "PARTY_REF",
        "patient_derived": false, "is_mandatory": true
    }));
    serde_json::from_value(definition).unwrap()
}

/// The `patient` parameter naming `subject`, with the plan's volume.
fn parameters(subject: &str) -> Vec<Supplied> {
    vec![
        Supplied {
            name: "target_volume".to_owned(),
            r#type: "Integer".to_owned(),
            value: json!(500),
        },
        Supplied {
            name: "patient".to_owned(),
            r#type: "PARTY_REF".to_owned(),
            value: json!({
                "_type": "PARTY_REF",
                "namespace": "ferrotask.test",
                "type": "PERSON",
                "id": {"_type": "GENERIC_ID", "value": subject, "scheme": "local"}
            }),
        },
    ]
}

/// A migrated store's application role, the subject's key, and
/// [`EXECUTION`] of `plan` created with `parameters` and activated
/// through `cdr`.
async fn activated(
    plan: &WorkPlan,
    parameters: &[Supplied],
    cdr: &FixtureCdr,
) -> (Store, SubjectKey, impl Sized + use<>) {
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key(&store).await;
    let definition = records::definition_of(&store, plan).await;
    let (caller, at) = (nurse(), at());
    let subject = PartyProxy::PartySelf(PartySelf { external_ref: None });
    executor::create(
        store.pool(),
        &Create {
            definition: plan,
            content_hash: &hex::encode(definition),
            loaded: Loaded::Usable,
            manifest: None,
            modules: None,
            subject_kind: &SubjectKind::Group,
            subject: &subject,
            ehr_id: None,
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
        &records::deployed(&store, &definition).await,
        recording(&key),
    )
    .await
    .unwrap();
    executor::activate(
        store.pool(),
        cdr,
        EXECUTION,
        None,
        plan,
        Act {
            caller: &caller,
            at: &at,
            reason: None,
        },
        recording(&key),
    )
    .await
    .unwrap();
    (store, key, (postgres, owner))
}

/// A nurse's `transition` of the first execution of task `item` by `verb`,
/// with the engine's moves after it reaching through `cdr`.
async fn moved(
    store: &Store,
    key: &SubjectKey,
    plan: &WorkPlan,
    cdr: &FixtureCdr,
    (item, verb): (&str, &str),
) -> Result<(), ExecutorError> {
    let uid = task_uuid(store, key, item, 1).await;
    let read = executor::task::read_task(store.pool(), uid, Some(key))
        .await
        .unwrap();
    let (caller, at) = (nurse(), at());
    let verb = serde_json::from_value(json!(verb)).unwrap();
    executor::task::transition(
        store.pool(),
        cdr,
        Transitioning {
            task: uid,
            expected: read.row_version,
            verb: &verb,
            definition: plan,
            task_definitions: &[],
            entries: Vec::new(),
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
    .map(|_| ())
}

/// Every task execution of item `item`, by execution number.
async fn executions(store: &Store, key: &SubjectKey, item: &str) -> Vec<TaskExecution> {
    let mut conn = store.pool().acquire().await.unwrap();
    let mut tasks: Vec<TaskExecution> = execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|stored| match stored.record {
            ItemExecution::TaskExecution(task) if task.item_id == item => Some(*task),
            _ => None,
        })
        .collect();
    tasks.sort_by_key(|task| task.execution_number);
    tasks
}

/// The state of the group execution of item `item`.
async fn group_state(store: &Store, key: &SubjectKey, item: &str) -> String {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::items(&mut conn, EXECUTION, Some(key))
        .await
        .unwrap()
        .into_iter()
        .find_map(|stored| match stored.record {
            ItemExecution::GroupExecution(group) if group.item_id == item => {
                Some(group.state.as_str().to_owned())
            }
            _ => None,
        })
        .unwrap()
}

#[tokio::test]
async fn the_next_member_s_focus_resolves_to_its_patient_s_ehr_in_the_move() {
    if !admitted("the_next_member_s_focus_resolves_to_its_patient_s_ehr_in_the_move") {
        return;
    }
    let plan = round(&group("body", "sequential", &[task("a"), focused("b")]));
    let cdr = cdr();
    let (store, key, _containers) =
        activated(&plan, &parameters("synthetic-subject-1"), &cdr).await;
    moved(&store, &key, &plan, &cdr, ("a", "commence"))
        .await
        .unwrap();
    moved(&store, &key, &plan, &cdr, ("a", "finish"))
        .await
        .unwrap();
    let reached = executions(&store, &key, "b").await;
    assert_eq!(1, reached.len(), "the next member is reached");
    assert_eq!(
        Some(HELD_IN),
        reached[0].ehr_id.as_ref().map(HierObjectId::value),
        "its focus resolves to the patient's EHR"
    );
    assert!(reached[0].focus.is_some());
    assert_eq!(
        "available",
        reached[0].state.as_str(),
        "and nothing gates it"
    );
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
async fn a_next_member_whose_patient_s_ehr_does_not_resolve_fails_with_its_reason() {
    if !admitted("a_next_member_whose_patient_s_ehr_does_not_resolve_fails_with_its_reason") {
        return;
    }
    let plan = round(&group("body", "sequential", &[task("a"), focused("b")]));
    let cdr = cdr();
    let (store, key, _containers) =
        activated(&plan, &parameters("synthetic-subject-9"), &cdr).await;
    moved(&store, &key, &plan, &cdr, ("a", "commence"))
        .await
        .unwrap();
    moved(&store, &key, &plan, &cdr, ("a", "finish"))
        .await
        .unwrap();
    let reached = executions(&store, &key, "b").await;
    assert_eq!(1, reached.len());
    assert_eq!(
        "failed",
        reached[0].state.as_str(),
        "a task whose patient's EHR does not resolve fails"
    );
    assert_eq!(None, reached[0].ehr_id);
    assert_eq!(
        "failed",
        group_state(&store, &key, "body").await,
        "and its required failure ends the group in the same move"
    );
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
async fn a_parallel_repeat_reached_as_the_next_member_creates_its_instances() {
    if !admitted("a_parallel_repeat_reached_as_the_next_member_creates_its_instances") {
        return;
    }
    let mut obs = task("obs");
    obs["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "parallel": true,
        "max_count": 3,
        "instance_is_focus": false
    });
    let plan = round(&group("body", "sequential", &[task("a"), obs]));
    let cdr = cdr();
    let (store, key, _containers) =
        activated(&plan, &parameters("synthetic-subject-1"), &cdr).await;
    assert_eq!(0, executions(&store, &key, "obs").await.len());
    moved(&store, &key, &plan, &cdr, ("a", "commence"))
        .await
        .unwrap();
    moved(&store, &key, &plan, &cdr, ("a", "finish"))
        .await
        .unwrap();
    let instances = executions(&store, &key, "obs").await;
    assert_eq!(
        vec![Some(1), Some(2), Some(3)],
        instances
            .iter()
            .map(|task| task.iteration)
            .collect::<Vec<_>>(),
        "a parallel repeat creates every instance when reached"
    );
    history::verify(store.pool(), EXECUTION).await.unwrap();
}

#[tokio::test]
async fn a_sequential_repeat_s_next_iteration_resolves_its_focus() {
    if !admitted("a_sequential_repeat_s_next_iteration_resolves_its_focus") {
        return;
    }
    let mut draw = focused("draw");
    draw["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "max_count": 3,
        "period": {"_type": "Iso8601_duration", "value": "PT6H"},
        "parallel": false,
        "instance_is_focus": false
    });
    let plan = round(&group("body", "parallel", &[draw]));
    let cdr = cdr();
    let (store, key, _containers) =
        activated(&plan, &parameters("synthetic-subject-1"), &cdr).await;
    moved(&store, &key, &plan, &cdr, ("draw", "commence"))
        .await
        .unwrap();
    moved(&store, &key, &plan, &cdr, ("draw", "finish"))
        .await
        .unwrap();
    let iterations = executions(&store, &key, "draw").await;
    assert_eq!(2, iterations.len(), "the next iteration is created");
    assert_eq!(Some(2), iterations[1].iteration);
    assert_eq!(
        Some(HELD_IN),
        iterations[1].ehr_id.as_ref().map(HierObjectId::value),
        "its focus resolves to the patient's EHR"
    );
    history::verify(store.pool(), EXECUTION).await.unwrap();
}
