// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A sequential repeat deferred by an unknown `until_condition`, applied
//! through the store (PROC 2.0.0 draft, `REPEAT_SPEC`, and "Data
//! requirements and change detection"): the deferral keeps the repeated
//! item open in its group, a re-read of a variable the condition reads
//! ends the repeat, starts the next iteration or keeps it deferred, the
//! item's timeout ends it, and an `until` that occurs while the next
//! iteration waits at its gate keeps that iteration from starting. Each
//! case says it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(
    clippy::disallowed_types,
    reason = "a test fixture built as canonical JSON, the wire seam of the generated model"
)]

use std::collections::BTreeMap;
use std::sync::Arc;

use ferrotask_engine::cdr::{Column, EhrId, Query, Rows};
use ferrotask_engine::change::watch::specs;
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_store::history;
use ferrotask_store::reread::{Rereading, reread};
use ferrotask_store::scope::{self, ScopeKind};
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys, SubjectKey};
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::watch::{self, NewWatch, Watched};
use ferrotask_testkit::cdr::FixtureCdr;
use ferrotask_testkit::containers::Postgres;
use ferrotask_testkit::seed::{NOTE_ARCHETYPE, NOTE_TEXT_PATH, TEMPLATE, TEMPLATE_ID};
use ferrotask_testkit::systems::FixtureSystems;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_rm::Generation;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::executor::{EXECUTION, activate, create, group, task, work_plan};
use crate::records::EHR;
use crate::support::{admitted, login_as, migrated};
use crate::timing::{
    fire, first_dose, group_state, moved, recording, states, stop, structure, timeout,
};

/// The context variable `stop`, read by a stored query and watched on the
/// notes.
fn external_stop() -> Value {
    json!({
        "_type": "EXTERNAL_VARIABLE", "name": "stop", "type": "Boolean",
        "patient_derived": true, "output": "stop", "refresh": "on_change",
        "populating_call": {"_type": "QUERY_CALL", "query_name": "org.example::stop",
            "query_version": "1.0.0"},
        "data_requirements": [{"_type": "DATA_REQUIREMENT", "name": "notes",
            "archetype_id": NOTE_ARCHETYPE, "template_id": TEMPLATE_ID,
            "elements": [{"_type": "ELEMENT_BINDING", "name": "text",
                "path": NOTE_TEXT_PATH, "rm_type": "DV_TEXT"}],
            "cardinality": "many"}]
    })
}

/// A plan whose body holds `members` beside the task `dose`, repeated at
/// most four times until `stop` is true, with `timeout` on `dose` when
/// given; `stop` is read by a stored query.
fn deferring(members: &[Value], dose_timeout: Option<Value>) -> WorkPlan {
    let mut dose = task("dose");
    dose["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "max_count": 4,
        "parallel": false,
        "instance_is_focus": false,
        "until_condition": {"_type": "BOOLEAN_CONTEXT_EXPRESSION", "expression": "$stop",
            "type": "Boolean"}
    });
    if let Some(bound) = dose_timeout {
        dose["timeout"] = bound;
    }
    let mut body = vec![dose];
    body.extend_from_slice(members);
    let mut definition =
        serde_json::to_value(work_plan(&group("body", "parallel", &body))).unwrap();
    definition["context"]
        .as_array_mut()
        .unwrap()
        .push(external_stop());
    serde_json::from_value(definition).unwrap()
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

/// A migrated store, its application role, the key of [`EHR`]'s subject,
/// and [`EXECUTION`] of `plan` created and activated at 12:00.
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

/// Activates `plan`, sets `stop` unknown and ends iteration 1 of `dose`,
/// which defers the next iteration.
async fn deferred(plan: &WorkPlan) -> (Store, Store, SubjectKey, Postgres) {
    let (owner, application, key, postgres) = activated(plan).await;
    stop(&application, &key, "unknown", None).await;
    first_dose(&application, &key).await;
    assert_eq!(
        1,
        deferrals(&application).await,
        "an unknown until_condition defers"
    );
    (owner, application, key, postgres)
}

async fn deferrals(store: &Store) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM occurrence WHERE mark = 'deferred'")
        .fetch_one(store.pool())
        .await
        .unwrap()
}

/// The CDR whose stored query answers `stop` with one row per value of
/// `answers`.
fn cdr(answers: &[&str]) -> FixtureCdr {
    FixtureCdr::default().with_rows(
        &Query::new("org.example::stop", "1.0.0"),
        Some(&EhrId::new(EHR)),
        Rows {
            columns: vec![Column {
                name: "stop".to_owned(),
                path: None,
            }],
            rows: answers
                .iter()
                .map(|answer| vec![RawValue::from_string((*answer).to_owned()).unwrap()])
                .collect(),
        },
    )
}

/// Arms a watch on the notes in the task plan's live scope, notes a
/// change, and reads `stop` again at 13:30 from `cdr`, as the watch lane
/// does.
async fn changed(store: &Store, key: &SubjectKey, plan: &WorkPlan, cdr: &FixtureCdr) {
    let mut tx = store.pool().begin().await.unwrap();
    let plan_scope = scope::scopes(&mut tx, EXECUTION)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.kind == ScopeKind::TaskPlan && row.left_at_seq.is_none())
        .expect("the task plan's live scope");
    let id = watch::arm(
        &mut tx,
        &NewWatch {
            execution_id: EXECUTION,
            scope: plan_scope.id,
            key_id: key.key_id(),
            archetype_id: NOTE_ARCHETYPE,
            template_id: Some(TEMPLATE_ID),
            variable: "stop",
        },
    )
    .await
    .unwrap();
    let watched = Watched {
        id,
        execution_id: EXECUTION,
        scope: plan_scope.id,
        variable: "stop".to_owned(),
    };
    assert!(
        watch::note(&mut tx, &watched, "contribution-1", None)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let now = "2027-01-04T13:30:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC);
    let [due] = {
        let mut conn = store.pool().acquire().await.unwrap();
        watch::due(&mut conn, EXECUTION, now.timestamp())
            .await
            .unwrap()
            .try_into()
            .unwrap()
    };
    let context: Vec<ContextVariable> =
        serde_json::from_value(serde_json::to_value(&plan.context).unwrap()).unwrap();
    let templates = Templates::new([openehr_its::opt14::from_xml(TEMPLATE).unwrap()]).unwrap();
    let spec = specs(&context, Generation::V1_2, &templates, "/context")
        .unwrap()
        .remove(0);
    let variable = context
        .into_iter()
        .find_map(|variable| match variable {
            ContextVariable::ExternalVariable(variable) => Some(*variable),
            _ => None,
        })
        .unwrap();
    reread(
        store.pool(),
        cdr,
        &FixtureSystems::default(),
        &Rereading {
            execution_id: EXECUTION,
            due: &due,
            variable: &variable,
            spec: &spec,
            artefact_hash: &[0xaa; 32],
            inputs: &BTreeMap::new(),
            now: &now,
        },
        recording(key),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_deferred_repeat_keeps_its_group_open() {
    if !admitted("a_deferred_repeat_keeps_its_group_open") {
        return;
    }
    let (_owner, application, key, _postgres) = deferred(&deferring(&[], None)).await;
    assert_eq!(vec!["completed"], states(&application, &key, "dose").await);
    assert_eq!(
        "underway",
        group_state(&application, &key, "body").await,
        "the repeated item is open while its next iteration is deferred"
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

// NOTE: PROC 2.0.0 draft, "Data requirements and change detection": a change of a watched
// variable re-evaluates a pending until_condition that reads it.
#[tokio::test]
async fn a_change_that_makes_the_condition_true_ends_the_deferred_repeat() {
    if !admitted("a_change_that_makes_the_condition_true_ends_the_deferred_repeat") {
        return;
    }
    let plan = deferring(&[], None);
    let (_owner, application, key, _postgres) = deferred(&plan).await;
    changed(&application, &key, &plan, &cdr(&["true"])).await;
    assert_eq!(0, deferrals(&application).await, "the deferral ended");
    assert_eq!(
        vec!["completed"],
        states(&application, &key, "dose").await,
        "a True until_condition ends the repeat"
    );
    assert_eq!("completed", group_state(&application, &key, "body").await);
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_change_that_makes_the_condition_false_starts_the_next_iteration() {
    if !admitted("a_change_that_makes_the_condition_false_starts_the_next_iteration") {
        return;
    }
    let plan = deferring(&[], None);
    let (_owner, application, key, _postgres) = deferred(&plan).await;
    changed(&application, &key, &plan, &cdr(&["false"])).await;
    assert_eq!(0, deferrals(&application).await, "the deferral ended");
    assert_eq!(
        vec!["completed", "available"],
        states(&application, &key, "dose").await,
        "a False until_condition lets iteration 2 start at its gate"
    );
    assert!(
        structure(&application, &key)
            .await
            .contains(&StructureEventKind::IterationCreated)
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_change_that_leaves_the_condition_unknown_keeps_it_deferred() {
    if !admitted("a_change_that_leaves_the_condition_unknown_keeps_it_deferred") {
        return;
    }
    let plan = deferring(&[], None);
    let (_owner, application, key, _postgres) = deferred(&plan).await;
    changed(&application, &key, &plan, &cdr(&["true", "false"])).await;
    assert_eq!(1, deferrals(&application).await, "still deferred");
    assert_eq!(vec!["completed"], states(&application, &key, "dose").await);
    assert_eq!("underway", group_state(&application, &key, "body").await);
}

// NOTE: PROC 2.0.0 draft, REPEAT_SPEC: unknown defers the iteration until it is known or the
// item's timeout fires.
#[tokio::test]
async fn the_item_s_timeout_ends_a_deferred_repeat() {
    if !admitted("the_item_s_timeout_ends_a_deferred_repeat") {
        return;
    }
    let plan = deferring(&[], Some(timeout("PT2H", "abandon")));
    let (_owner, application, key, _postgres) = deferred(&plan).await;
    let key = Arc::new(key);
    assert!(
        fire(&application, &key, "replica", "2027-01-04T13:59:00Z")
            .await
            .is_empty(),
        "nothing is due before the timeout iteration 1 was armed with"
    );
    assert_eq!(
        vec!["deferral".to_owned()],
        fire(&application, &key, "replica", "2027-01-04T14:00:00Z").await
    );
    assert_eq!(0, deferrals(&application).await, "the deferral ended");
    assert_eq!(vec!["completed"], states(&application, &key, "dose").await);
    assert_eq!(
        "completed",
        group_state(&application, &key, "body").await,
        "the repeat ends as its last iteration ended"
    );
    assert!(
        structure(&application, &key)
            .await
            .contains(&StructureEventKind::TimerFired)
    );
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}

// NOTE: PROC 2.0.0 draft, REPEAT_SPEC: `until` is an event after which no further iteration
// starts.
#[tokio::test]
async fn an_until_while_the_next_iteration_waits_at_its_gate_keeps_it_from_starting() {
    if !admitted("an_until_while_the_next_iteration_waits_at_its_gate_keeps_it_from_starting") {
        return;
    }
    let mut dose = task("dose");
    dose["repeat"] = json!({
        "_type": "REPEAT_SPEC",
        "max_count": 4,
        "period": {"_type": "Iso8601_duration", "value": "PT6H"},
        "parallel": false,
        "instance_is_focus": false,
        "until": {"_type": "ITEM_EVENT", "item_id": "wean", "states": ["completed"]}
    });
    let plan = work_plan(&group("body", "parallel", &[dose, task("wean")]));
    let (_owner, application, key, _postgres) = activated(&plan).await;
    first_dose(&application, &key).await;
    assert_eq!(
        vec!["completed", "planned"],
        states(&application, &key, "dose").await,
        "iteration 2 waits at its gate, six hours after iteration 1 started"
    );
    moved(
        &application,
        &key,
        ("wean", 1),
        ("commence", "underway", "2027-01-04T13:10:00Z"),
    )
    .await;
    moved(
        &application,
        &key,
        ("wean", 1),
        ("finish", "completed", "2027-01-04T13:20:00Z"),
    )
    .await;
    assert_eq!(
        vec!["completed", "cancelled"],
        states(&application, &key, "dose").await,
        "the iteration waiting at its gate never starts after the until"
    );
    assert_eq!("completed", group_state(&application, &key, "body").await);
    history::verify(application.pool(), EXECUTION)
        .await
        .unwrap();
}
