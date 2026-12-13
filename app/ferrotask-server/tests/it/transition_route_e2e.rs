// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The statements one task transition through the REST API runs, from the
//! route's read to the commit, stay flat as its execution grows: a
//! `commence` of one task in a parallel group of 16 and of 64 tasks,
//! counted by `pg_stat_statements` for the application's role and held to
//! the `http_transition` ceiling (`docs/architecture.md` section 16, #885).
//! No specification governs the count: our own design. The case says it
//! skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(clippy::disallowed_types, reason = "the binding's bodies are JSON")]

use ferrotask_server::api::BASE;
use ferrotask_testkit::statements;
use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::api_e2e::{Case, answer, approve, case, definition_id, deploy, item, work_plan};
use crate::settings_e2e::{admitted, deviates_on_ehrbase};

/// The sizes of the parallel group the moving task is in.
const SIZES: [usize; 2] = [16, 64];

/// [`work_plan`] at `version` whose body runs `size` tasks in parallel.
fn wide(version: &str, size: usize) -> Value {
    let mut plan = work_plan(version, "Wide round");
    let members: Vec<Value> = (0..size)
        .map(|n| {
            json!({
                "_type": "PERFORMABLE_TASK", "id": format!("t{n}"), "archetype_node_id": "id9",
                "name": {"_type": "DV_TEXT", "value": format!("t{n}")}, "required": true
            })
        })
        .collect();
    let body = &mut plan["plans"][0]["body"];
    body["ordering"] = json!("parallel");
    body["members"] = json!(members);
    if let Some(group) = body.as_object_mut() {
        group.remove("discretionary_items");
    }
    plan
}

/// The statements a `commence` of one task through the REST API runs, in
/// an execution of `size` parallel tasks.
async fn counted(case: &Case, size: usize) -> i64 {
    let version = format!("1.{size}.0");
    let (status, loaded) = case.post("/definition", &wide(&version, size)).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    let (status, deployed) = case.post("/deployment", &deploy(&version)).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    let (status, created) = case.create(&definition_id(&version), json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    let (task, state) = item(case, &execution, "t0").await;
    assert_eq!("available", state);
    let path = format!("/task_execution/{task}");
    let tag = case.tag(&path).await;
    statements::reset(case.stores.owner.pool()).await.unwrap();
    let (status, moved) = answer(
        case.client
            .post(format!("{}{BASE}{path}/transition", case.base))
            .header("If-Match", &tag)
            .json(&json!({"transition": "commence"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let counted = statements::count(case.stores.owner.pool(), "task_app")
        .await
        .unwrap();
    assert_eq!(StatusCode::CREATED, status, "{moved}");
    counted
}

#[tokio::test]
async fn an_http_transition_runs_as_many_statements_at_16_and_at_64_tasks() {
    const CASE: &str = "an_http_transition_runs_as_many_statements_at_16_and_at_64_tasks";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's stored query name carries the version (#655).
    deviates_on_ehrbase(&[655], CASE, Box::pin(flat())).await;
}

async fn flat() {
    let case = Box::pin(case()).await;
    let mut counts = Vec::with_capacity(SIZES.len());
    for size in SIZES {
        counts.push(counted(&case, size).await);
    }
    eprintln!("http_transition statements at {SIZES:?} tasks: {counts:?}");
    assert_eq!(counts[0], counts[1], "flat in the group's size: {counts:?}");
    statements::within("http_transition", counts[1]).unwrap();
}
