// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Preconditions, exit conditions and state triggers evaluated at run time
//! through the store (PROC 2.0.0 draft, "Availability", `EXIT_SPEC`,
//! `STATE_TRIGGER`, "Engine moves, confirmation and the never-list" and
//! rule E23): a change of a variable a condition reads re-evaluates it, a
//! workflow-derived move takes effect at once, a patient-derived one with
//! `confirmation` `required` is proposed, and a precondition over data not
//! recorded raises a `data_absent` proposal. Each case says it skipped and
//! returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use ferrotask_engine::moves::proposal::Decider;
use ferrotask_store::choice::{self, Deciding};
use ferrotask_store::execution::{self, Change};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::unit::Unit;
use ferrotask_store::{history, subject, timing};
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::containers::Postgres;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::context_value::ContextValue;
use serde_json::{Value, json};

use crate::executor::{EXECUTION, activate, create, group, nurse, task, work_plan};
use crate::records::EHR;
use crate::support::{admitted, login_as, migrated};
use crate::timing::{recording, states};

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn condition(expression: &str) -> Value {
    json!({"_type": "CONTEXT_EXPRESSION", "expression": expression, "type": "Boolean"})
}

/// `variables` of the plan context, each `(name, type, patient_derived)`.
fn plan(body: &Value, variables: &[(&str, &str, bool)]) -> WorkPlan {
    let mut definition = serde_json::to_value(work_plan(body)).unwrap();
    for (name, ty, patient) in variables {
        definition["context"].as_array_mut().unwrap().push(json!({
            "_type": "LOCAL_VARIABLE", "name": name, "type": ty, "patient_derived": patient
        }));
    }
    serde_json::from_value(definition).unwrap()
}

/// The task `dose` with `start`, and `exit` when given, beside `later`.
fn dose(start: Option<Value>, exit: Option<Value>) -> Value {
    let mut dose = task("dose");
    if let Some(start) = start {
        dose["start"] = start;
    }
    if let Some(exit) = exit {
        dose["exit"] = exit;
    }
    group("body", "parallel", &[dose, task("later")])
}

fn start_spec(preconditions: &[&str], events: &[Value]) -> Value {
    let mut start = json!({"_type": "START_SPEC", "override": "prohibited",
        "confirmation": "required"});
    if !preconditions.is_empty() {
        start["preconditions"] =
            Value::Array(preconditions.iter().map(|text| condition(text)).collect());
    }
    if !events.is_empty() {
        start["events"] = Value::Array(events.to_vec());
    }
    start
}

/// A migrated store, its application role, the subject's key and
/// [`EXECUTION`] of `plan` created and activated.
async fn activated(plan: &WorkPlan) -> (Store, Store, SubjectKey, Postgres) {
    let (postgres, owner) = migrated().await;
    crate::records::artefact(&owner, plan).await;
    let application = login_as(&postgres, &owner, "ferrotask_application").await;
    crate::records::definition(&application).await;
    let kek = Kek::new("kek-1", &[0x4b; 32]).unwrap();
    let key = subject::key_for(application.pool(), EHR, &lookup(), &kek)
        .await
        .unwrap();
    create(&application, plan, &key).await.unwrap();
    activate(&application, plan, &key).await.unwrap();
    (owner, application, key, postgres)
}

/// Sets `variable` to `value` at `as_of` and lets the store re-evaluate
/// the conditions that read it.
async fn set(store: &Store, key: &SubjectKey, variable: &str, value: Value, as_of: &str) {
    let value: ContextValue = serde_json::from_value(json!({
        "_type": "CONTEXT_VALUE",
        "uid": {"_type": "HIER_OBJECT_ID", "value": format!("6f1c2d3e-0000-4000-8000-000000000001::{}", variable)},
        "work_plan_execution": {"_type": "HIER_OBJECT_ID", "value": EXECUTION.to_string()},
        "variable": variable,
        "state": "present",
        "value": value,
        "as_of": {"_type": "Iso8601_date_time", "value": as_of}
    }))
    .unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    execution::write(
        &mut tx,
        EXECUTION,
        &Change {
            values: vec![&value],
            ..Change::default()
        },
        crate::records::pending([crate::events::context(0, variable)]),
        recording(key),
    )
    .await
    .unwrap();
    let now = format!("{as_of}[UTC]")
        .replace('Z', "+00:00")
        .parse()
        .unwrap();
    timing::notify::reevaluate(
        &mut Unit::new(&mut tx),
        &FixtureCdr::default(),
        EXECUTION,
        Some(variable),
        &now,
        recording(key),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// Each proposal of [`EXECUTION`] as `(kind, state)`, oldest first.
async fn proposals(store: &Store) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT record ->> 'kind', proposal_state FROM proposal WHERE execution_id = $1 \
         ORDER BY record -> 'created_time' ->> 'value', proposal_id",
    )
    .bind(EXECUTION)
    .fetch_all(store.pool())
    .await
    .unwrap()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(kind, state)| ((*kind).to_owned(), (*state).to_owned()))
        .collect()
}

// NOTE: PROC 2.0.0 draft, "Availability": false keeps the task planned, absent-driven raises a
// data_absent proposal, and true enables it; a workflow-derived enable takes effect at once.
/// A dose task whose start waits for a patient-derived precondition on the
/// recorded lactate, `$lactate > 2.0`.
fn lactate_gated() -> WorkPlan {
    plan(
        &dose(Some(start_spec(&["$lactate > 2.0"], &[])), None),
        &[("lactate", "Real", true)],
    )
}

/// Records a lactate of 4.5 at 12:10, which meets the precondition.
async fn raise_lactate(application: &Store, key: &SubjectKey) {
    set(
        application,
        key,
        "lactate",
        json!(4.5),
        "2027-01-04T12:10:00Z",
    )
    .await;
}

#[tokio::test]
async fn a_workflow_precondition_waits_asks_for_absent_data_and_enables_once_true() {
    if !admitted("a_workflow_precondition_waits_asks_for_absent_data_and_enables_once_true") {
        return;
    }
    let plan = plan(
        &dose(Some(start_spec(&["$ready"], &[])), None),
        &[("ready", "Boolean", false)],
    );
    let (_owner, application, key, _postgres) = activated(&plan).await;
    assert_eq!(vec!["planned"], states(&application, &key, "dose").await);
    assert_eq!(
        pairs(&[("data_absent", "pending")]),
        proposals(&application).await,
        "a precondition over data not recorded asks for it"
    );
    set(
        &application,
        &key,
        "ready",
        json!(false),
        "2027-01-04T12:10:00Z",
    )
    .await;
    assert_eq!(vec!["planned"], states(&application, &key, "dose").await);
    assert_eq!(
        pairs(&[("data_absent", "withdrawn")]),
        proposals(&application).await,
        "a false precondition no longer asks for data"
    );
    set(
        &application,
        &key,
        "ready",
        json!(true),
        "2027-01-04T12:20:00Z",
    )
    .await;
    assert_eq!(vec!["available"], states(&application, &key, "dose").await);
    assert_eq!(
        1,
        proposals(&application).await.len(),
        "nothing more proposed"
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_patient_derived_precondition_proposes_the_enable() {
    if !admitted("a_patient_derived_precondition_proposes_the_enable") {
        return;
    }
    let plan = lactate_gated();
    let (_owner, application, key, _postgres) = activated(&plan).await;
    raise_lactate(&application, &key).await;
    assert_eq!(vec!["planned"], states(&application, &key, "dose").await);
    assert_eq!(
        pairs(&[("data_absent", "withdrawn"), ("enable", "pending")]),
        proposals(&application).await
    );
    set(
        &application,
        &key,
        "lactate",
        json!(4.8),
        "2027-01-04T12:20:00Z",
    )
    .await;
    assert_eq!(
        2,
        proposals(&application).await.len(),
        "no second pending proposal"
    );
    set(
        &application,
        &key,
        "lactate",
        json!(1.0),
        "2027-01-04T12:30:00Z",
    )
    .await;
    assert_eq!(
        pairs(&[("data_absent", "withdrawn"), ("enable", "withdrawn")]),
        proposals(&application).await,
        "a proposal whose condition no longer holds is withdrawn"
    );
}

fn exit_spec(expression: &str) -> Value {
    json!({"_type": "EXIT_SPEC", "condition": condition(expression), "interrupting": false,
        "outcome": "cancelled", "confirmation": "required"})
}

#[tokio::test]
async fn an_exit_condition_ends_the_scope_once_true_or_is_proposed_on_patient_data() {
    if !admitted("an_exit_condition_ends_the_scope_once_true_or_is_proposed_on_patient_data") {
        return;
    }
    let plan = plan(
        &dose(None, Some(exit_spec("$stop or $lactate > 4.0"))),
        &[("stop", "Boolean", false), ("lactate", "Real", true)],
    );
    let (_owner, application, key, _postgres) = activated(&plan).await;
    assert_eq!(vec!["available"], states(&application, &key, "dose").await);
    set(
        &application,
        &key,
        "lactate",
        json!(5.0),
        "2027-01-04T12:10:00Z",
    )
    .await;
    assert_eq!(vec!["available"], states(&application, &key, "dose").await);
    assert_eq!(pairs(&[("exit", "pending")]), proposals(&application).await);

    let workflow = plan_with_exit("$stop");
    let (_owner, application, key, _postgres) = activated(&workflow).await;
    set(
        &application,
        &key,
        "stop",
        json!(false),
        "2027-01-04T12:10:00Z",
    )
    .await;
    assert_eq!(vec!["available"], states(&application, &key, "dose").await);
    set(
        &application,
        &key,
        "stop",
        json!(true),
        "2027-01-04T12:20:00Z",
    )
    .await;
    assert_eq!(
        vec!["cancelled"],
        states(&application, &key, "dose").await,
        "a workflow exit condition ends the scope at once"
    );
    assert_eq!(pairs(&[]), proposals(&application).await);
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

fn plan_with_exit(expression: &str) -> WorkPlan {
    plan(
        &dose(None, Some(exit_spec(expression))),
        &[("stop", "Boolean", false)],
    )
}

// NOTE: PROC 2.0.0 draft, STATE_TRIGGER: becomes_true occurs on a change from not True to True
// after arming.
#[tokio::test]
async fn a_state_trigger_start_event_occurs_on_its_change_to_true() {
    if !admitted("a_state_trigger_start_event_occurs_on_its_change_to_true") {
        return;
    }
    let trigger = json!({"_type": "STATE_TRIGGER", "condition": condition("$go"),
        "edge": "becomes_true"});
    let plan = plan(
        &dose(Some(start_spec(&[], &[trigger])), None),
        &[("go", "Boolean", false)],
    );
    let (_owner, application, key, _postgres) = activated(&plan).await;
    assert_eq!(vec!["planned"], states(&application, &key, "dose").await);
    set(
        &application,
        &key,
        "go",
        json!(false),
        "2027-01-04T12:10:00Z",
    )
    .await;
    assert_eq!(vec!["planned"], states(&application, &key, "dose").await);
    set(
        &application,
        &key,
        "go",
        json!(true),
        "2027-01-04T12:20:00Z",
    )
    .await;
    assert_eq!(vec!["available"], states(&application, &key, "dose").await);
    assert_eq!(pairs(&[]), proposals(&application).await);
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

/// The uid of the pending proposal of `kind`.
async fn pending(store: &Store, kind: &str) -> String {
    sqlx::query_scalar(
        "SELECT proposal_id FROM proposal WHERE execution_id = $1 AND record ->> 'kind' = $2 \
         AND proposal_state = 'pending'",
    )
    .bind(EXECUTION)
    .bind(kind)
    .fetch_one(store.pool())
    .await
    .unwrap()
}

/// Confirms (`true`) or rejects the pending proposal of `kind` as a nurse.
async fn decide(store: &Store, key: &SubjectKey, kind: &str, confirm: bool) {
    let proposal = pending(store, kind).await;
    let actor = nurse().actor;
    let now = "2027-01-04T13:00:00+00:00[UTC]".parse().unwrap();
    let deciding = Deciding {
        proposal: &proposal,
        decider: Decider::Performer,
        actor: &actor,
        reason: None,
        now: &now,
    };
    let cdr = FixtureCdr::default();
    if confirm {
        choice::confirm(store.pool(), &cdr, deciding, recording(key))
            .await
            .unwrap();
    } else {
        choice::reject(store.pool(), &cdr, deciding, recording(key))
            .await
            .unwrap();
    }
}

// NOTE: PROC 2.0.0 draft, "Engine moves, confirmation and the never-list": a confirmed move is the
// person's act; "Availability": a rejected enable leaves the task planned.
#[tokio::test]
async fn a_proposed_enable_is_applied_on_confirmation_and_left_on_rejection() {
    if !admitted("a_proposed_enable_is_applied_on_confirmation_and_left_on_rejection") {
        return;
    }
    let plan = lactate_gated();
    let (_owner, application, key, _postgres) = activated(&plan).await;
    raise_lactate(&application, &key).await;
    decide(&application, &key, "enable", false).await;
    assert_eq!(vec!["planned"], states(&application, &key, "dose").await);
    raise_lactate(&application, &key).await;
    assert_eq!(
        "rejected",
        proposals(&application).await[1].1,
        "a rejected move is not proposed again while its basis is unchanged"
    );
    set(
        &application,
        &key,
        "lactate",
        json!(5.0),
        "2027-01-04T13:10:00Z",
    )
    .await;
    decide(&application, &key, "enable", true).await;
    assert_eq!(vec!["available"], states(&application, &key, "dose").await);
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

// NOTE: PROC 2.0.0 draft, "Availability": confirming a data_absent proposal applies start_early,
// rejecting it cancel, or abandon for a required task.
#[tokio::test]
async fn a_data_absent_proposal_starts_the_task_early_or_settles_it() {
    if !admitted("a_data_absent_proposal_starts_the_task_early_or_settles_it") {
        return;
    }
    let plan = lactate_gated();
    let (_owner, application, key, _postgres) = activated(&plan).await;
    decide(&application, &key, "data_absent", true).await;
    assert_eq!(vec!["available"], states(&application, &key, "dose").await);

    let (_owner, application, key, _postgres) = activated(&plan).await;
    decide(&application, &key, "data_absent", false).await;
    assert_eq!(
        vec!["abandoned"],
        states(&application, &key, "dose").await,
        "a required task is abandoned"
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_proposed_exit_ends_the_scope_once_confirmed() {
    if !admitted("a_proposed_exit_ends_the_scope_once_confirmed") {
        return;
    }
    let plan = plan(
        &dose(None, Some(exit_spec("$lactate > 4.0"))),
        &[("lactate", "Real", true)],
    );
    let (_owner, application, key, _postgres) = activated(&plan).await;
    set(
        &application,
        &key,
        "lactate",
        json!(5.0),
        "2027-01-04T12:10:00Z",
    )
    .await;
    decide(&application, &key, "exit", false).await;
    assert_eq!(vec!["available"], states(&application, &key, "dose").await);
    set(
        &application,
        &key,
        "lactate",
        json!(6.0),
        "2027-01-04T13:10:00Z",
    )
    .await;
    decide(&application, &key, "exit", true).await;
    assert_eq!(vec!["cancelled"], states(&application, &key, "dose").await);
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_patient_derived_trigger_is_proposed_and_occurs_once_confirmed() {
    if !admitted("a_patient_derived_trigger_is_proposed_and_occurs_once_confirmed") {
        return;
    }
    let trigger = json!({"_type": "STATE_TRIGGER", "condition": condition("$lactate > 2.0"),
        "edge": "becomes_true"});
    let plan = plan(
        &dose(Some(start_spec(&[], &[trigger])), None),
        &[("lactate", "Real", true)],
    );
    let (_owner, application, key, _postgres) = activated(&plan).await;
    raise_lactate(&application, &key).await;
    assert_eq!(vec!["planned"], states(&application, &key, "dose").await);
    assert_eq!(
        pairs(&[("trigger", "pending")]),
        proposals(&application).await
    );
    decide(&application, &key, "trigger", true).await;
    assert_eq!(vec!["available"], states(&application, &key, "dose").await);
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}
