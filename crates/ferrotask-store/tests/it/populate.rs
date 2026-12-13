// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An external variable read through its populating call and stored
//! (PROC 2.0.0 draft, the `EXTERNAL_VARIABLE`, `QUERY_CALL`, `SYSTEM_CALL`
//! and `CONTEXT_VALUE` classes, "Group subjects"): the value kept as a
//! `CONTEXT_VALUE`, sealed for an individual, with its `RECORD_EVENT`; in
//! a group-subject execution read against the focused item execution's
//! EHR and scoped to it; and a refused call storing nothing.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use std::collections::BTreeMap;

use ferrotask_engine::cdr::{Column, EhrId, Query, Rows};
use ferrotask_engine::populate::PopulateError as CallError;
use ferrotask_store::execution;
use ferrotask_store::history;
use ferrotask_store::populate::{PopulateError, Populating, populate};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::store::Store;
use ferrotask_testkit::cdr::{FixtureCdr, FixtureError};
use ferrotask_testkit::systems::FixtureSystems;
use openehr_cds::draft::cds_3_0::result::value_state::ValueState;
use openehr_proc::draft::proc_2_0::definition::external_variable::ExternalVariable;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::records::{self, EHR, recording, task_of};
use crate::support::{admitted, login_as, migrated};

const INDIVIDUAL: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0e01);
const GROUP: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0e02);

fn query() -> Query {
    Query::new("org.example::latest_bp", "1.0.0")
}

fn variable(call: &Value, output: &str) -> ExternalVariable {
    serde_json::from_value(json!({
        "_type": "EXTERNAL_VARIABLE",
        "name": "pressure",
        "type": "Integer",
        "patient_derived": true,
        "populating_call": call,
        "output": output,
        "refresh": "on_use"
    }))
    .unwrap()
}

fn query_call() -> ExternalVariable {
    variable(
        &json!({"_type": "QUERY_CALL", "query_name": "org.example::latest_bp",
            "query_version": "1.0.0"}),
        "systolic",
    )
}

fn cdr(systolic: &str) -> FixtureCdr {
    FixtureCdr::default().with_rows(
        &query(),
        Some(&EhrId::new(EHR)),
        Rows {
            columns: vec![Column {
                name: "systolic".to_owned(),
                path: None,
            }],
            rows: vec![vec![RawValue::from_string(systolic.to_owned()).unwrap()]],
        },
    )
}

fn now() -> jiff::ZonedDateTime {
    "2027-01-04T13:00:00+01:00[Europe/Amsterdam]"
        .parse()
        .unwrap()
}

async fn read(
    store: &Store,
    execution: Uuid,
    scope: Option<Uuid>,
    variable: &ExternalVariable,
    cdr: &FixtureCdr,
    systems: &FixtureSystems,
    key: Option<&SubjectKey>,
) -> Result<
    ferrotask_store::populate::Stored,
    PopulateError<FixtureError, ferrotask_testkit::systems::FixtureSystemError>,
> {
    let inputs = BTreeMap::new();
    let now = now();
    populate(
        store.pool(),
        cdr,
        systems,
        &Populating {
            execution_id: execution,
            variable,
            scope,
            inputs: &inputs,
            now: &now,
        },
        recording(key),
    )
    .await
}

async fn values(store: &Store, execution: Uuid, key: Option<&SubjectKey>) -> Vec<ContextValue> {
    let mut conn = store.pool().acquire().await.unwrap();
    execution::values(&mut conn, execution, key).await.unwrap()
}

async fn context_events(store: &Store, execution: Uuid) -> usize {
    history::rows(store.pool(), execution)
        .await
        .unwrap()
        .into_iter()
        .filter(|row| row.key_id.is_none())
        .filter_map(|row| history::decode(&row.event_kind, &row.body).unwrap())
        .filter(|event| {
            ferrotask_engine::history::read::change(event)
                .and_then(|change| change.get("_type"))
                .is_some_and(|class| class == "CONTEXT_VALUE")
        })
        .count()
}

/// Whether the stored value of `execution` is sealed.
async fn sealed(store: &Store, execution: Uuid) -> bool {
    sqlx::query_scalar(
        "SELECT record_sealed IS NOT NULL FROM context_value WHERE execution_id = $1",
    )
    .bind(execution)
    .fetch_one(store.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_query_call_stores_its_value_sealed_with_its_context_event() {
    if !admitted("a_query_call_stores_its_value_sealed_with_its_context_event") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    records::seed(&store, INDIVIDUAL, Some(&key), "underway").await;
    let systems = FixtureSystems::default();

    let stored = read(
        &store,
        INDIVIDUAL,
        None,
        &query_call(),
        &cdr("142"),
        &systems,
        Some(&key),
    )
    .await
    .unwrap();
    assert_eq!(ValueState::Present, stored.value.state);
    let kept = values(&store, INDIVIDUAL, Some(&key)).await;
    assert_eq!(vec![stored.value.clone()], kept);
    assert_eq!(Some(&json!(142)), kept[0].value.as_deref());
    assert_eq!(None, kept[0].scope, "the execution's own value");
    assert!(
        sealed(&store, INDIVIDUAL).await,
        "sealed under the subject's key"
    );
    assert_eq!(1, context_events(&store, INDIVIDUAL).await);

    read(
        &store,
        INDIVIDUAL,
        None,
        &query_call(),
        &cdr("150"),
        &systems,
        Some(&key),
    )
    .await
    .unwrap();
    assert_eq!(
        Some(&json!(150)),
        values(&store, INDIVIDUAL, Some(&key)).await[0]
            .value
            .as_deref(),
        "a later read replaces the value"
    );
    assert_eq!(2, context_events(&store, INDIVIDUAL).await);

    let refused = read(
        &store,
        INDIVIDUAL,
        None,
        &query_call(),
        &cdr("160").failing(),
        &systems,
        Some(&key),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            refused,
            PopulateError::Call(CallError::Query(FixtureError::Refused))
        ),
        "{refused:?}"
    );
    assert_eq!(
        Some(&json!(150)),
        values(&store, INDIVIDUAL, Some(&key)).await[0]
            .value
            .as_deref(),
        "a refused call leaves the value as it was"
    );
    assert_eq!(
        2,
        context_events(&store, INDIVIDUAL).await,
        "and records nothing"
    );
}

#[tokio::test]
async fn a_group_subject_value_is_read_against_the_focused_items_ehr() {
    if !admitted("a_group_subject_value_is_read_against_the_focused_items_ehr") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    // NOTE: PROC 2.0.0 draft, "Group subjects": the focused item execution holds the patient's EHR.
    let key = crate::support::subject_key();
    records::seed_with(&store, GROUP, Some(&key), "underway", false, true).await;
    let systems = FixtureSystems::default();

    let unscoped = read(
        &store,
        GROUP,
        None,
        &query_call(),
        &cdr("142"),
        &systems,
        None,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(unscoped, PopulateError::NoEhr),
        "a group has no EHR of its own: {unscoped:?}"
    );
    let stored = read(
        &store,
        GROUP,
        Some(task_of(GROUP)),
        &query_call(),
        &cdr("142"),
        &systems,
        Some(&key),
    )
    .await
    .unwrap();
    assert_eq!(
        Some(task_of(GROUP).to_string()),
        stored
            .value
            .scope
            .as_ref()
            .map(|scope| scope.value().to_owned()),
        "scoped to the focused item execution"
    );
    assert_eq!(vec![stored.value], values(&store, GROUP, Some(&key)).await);
}

#[tokio::test]
async fn a_system_call_stores_its_output() {
    if !admitted("a_system_call_stores_its_output") {
        return;
    }
    let (postgres, owner) = migrated().await;
    let store = login_as(&postgres, &owner, "ferrotask_application").await;
    let key = crate::support::subject_key();
    records::seed(&store, INDIVIDUAL, Some(&key), "underway").await;
    let systems = FixtureSystems::default().with_answer("lab", "pressure", &[("value", "138")]);
    let called = variable(
        &json!({"_type": "SYSTEM_CALL", "service": {"_type": "DV_URI", "value": "lab"},
            "operation": "pressure"}),
        "value",
    );
    read(
        &store,
        INDIVIDUAL,
        None,
        &called,
        &FixtureCdr::default(),
        &systems,
        Some(&key),
    )
    .await
    .unwrap();
    assert_eq!(1, systems.requests().len(), "one call");
    assert_eq!(
        Some(&json!(138)),
        values(&store, INDIVIDUAL, Some(&key)).await[0]
            .value
            .as_deref()
    );
    assert_eq!(1, context_events(&store, INDIVIDUAL).await);
}
