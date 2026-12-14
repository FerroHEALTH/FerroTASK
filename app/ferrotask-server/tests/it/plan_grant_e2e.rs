// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A grant on a work plan definition through its approval rows (the
//! governance profile, "Grants on plans"; PROC 2.0.0 draft, "Task
//! priority", rule E29): a clinical approver grants the patient-derived
//! priority of a task, which then applies under the grant with its
//! authorisation recorded, while the same plan without the grant proposes
//! it.
#![expect(
    clippy::disallowed_types,
    reason = "the API's bodies are read and written as JSON, the wire seam"
)]

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::api_e2e::{Case, approve, case, code, definition_id, item, send, work_plan};
use crate::executing::{approve_setting, switch};
use crate::settings_e2e::{admitted, deviates_on_ehrbase};

/// [`work_plan`] at `version` whose task `record` takes its priority from
/// the patient-derived parameter `screen_priority`.
fn prioritised(version: &str) -> Value {
    let mut plan = work_plan(version, "API priority");
    plan["context"] = json!([{
        "_type": "PARAMETER_VARIABLE",
        "name": "screen_priority",
        "type": "Terminology_code",
        "patient_derived": true,
        "is_mandatory": true
    }]);
    plan["plans"][0]["body"]["members"][0]["priority"] =
        json!({"_type": "CONTEXT_EXPRESSION", "expression": "$screen_priority"});
    plan
}

/// A grant on the approval rows naming `tasks` and `outputs`.
fn grant(tasks: &[&str], outputs: &[&str]) -> Value {
    json!({
        "_type": "AUTOMATION_GRANT",
        "tasks": tasks,
        "outputs": outputs,
        "reason": "the screen sets the culture priority",
        "risk_reference": "risk-3",
        "basis": {
            "art22": "law",
            "art9": "substantial_public_interest",
            "measures_reference": "measures-1",
            "assessment_reference": "dpia-1"
        }
    })
}

/// Maps the plan's author `author` to an identity, so an approver can be
/// shown to differ from them, and waits until the server serves it.
async fn authors(case: &Case) {
    let (status, _, roles) = send(
        case,
        &case.admin,
        (Method::GET, "/setting/roles"),
        (None, None),
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{roles}");
    let mut value = roles["value"].clone();
    value["authors"] = json!(["author"]);
    approve_setting(&case.stores, "roles", &value.to_string()).await;
    for _ in 0..100 {
        let (_, _, served) = send(
            case,
            &case.admin,
            (Method::GET, "/setting/roles"),
            (None, None),
            None,
        )
        .await;
        if served["value"]["authors"] == json!(["author"]) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the server never served the author table");
}

/// Creates and activates an execution of [`prioritised`] at `version` with
/// `screen_priority` at `stat`, answering its uid.
async fn running(case: &Case, version: &str) -> String {
    let stat = json!([{
        "name": "screen_priority",
        "type": "Terminology_code",
        "value": {"_type": "Terminology_code", "terminology_id": "openehr", "code_string": "stat"}
    }]);
    let (status, created) = case
        .create(&definition_id(version), json!({"parameters": stat}))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    execution
}

/// The priority code of the task `record` of `execution`, `None` when it
/// has none.
async fn priority(case: &Case, execution: &str) -> Option<String> {
    let (record, _) = item(case, execution, "record").await;
    let (status, task) = case.get(&format!("/task_execution/{record}")).await;
    assert_eq!(StatusCode::OK, status, "{task}");
    task["priority"]["code_string"].as_str().map(str::to_owned)
}

#[tokio::test]
async fn a_grant_on_a_plan_lets_a_patient_derived_priority_apply() {
    const CASE: &str = "a_grant_on_a_plan_lets_a_patient_derived_priority_apply";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(granted())).await;
}

async fn granted() {
    let case = Box::pin(case()).await;
    authors(&case).await;
    for version in ["4.0.0", "4.1.0"] {
        let (status, loaded) = case.post("/definition", &prioritised(version)).await;
        assert_eq!(StatusCode::CREATED, status, "{loaded}");
        approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    }
    let rows = format!("/definition/{}/approval", definition_id("4.0.0"));
    let none = (None, None);

    let (status, _, refused) = case
        .act(
            Some("approver"),
            (Method::POST, &rows),
            none,
            Some(&grant(&["record"], &["note"])),
        )
        .await;
    assert_eq!(
        (StatusCode::BAD_REQUEST, "P-REQUEST"),
        (status, code(&refused)),
        "a grant on a plan names tasks, not outputs: {refused}"
    );
    let (status, _, refused) = case
        .act(
            Some("approver"),
            (Method::POST, &rows),
            none,
            Some(&grant(&["review"], &[])),
        )
        .await;
    assert_eq!(
        (StatusCode::UNPROCESSABLE_ENTITY, "P-POLICY"),
        (status, code(&refused)),
        "review has no patient-derived priority: {refused}"
    );
    let (status, _, enabled) = case
        .act(
            Some("approver"),
            (Method::POST, &rows),
            none,
            Some(&grant(&["record"], &[])),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{enabled}");
    assert_eq!(
        ("AUTOMATION_GRANT", &json!(["record"]), &json!([])),
        (
            enabled["_type"].as_str().unwrap(),
            &enabled["tasks"],
            &enabled["outputs"]
        ),
        "{enabled}"
    );
    let uid = enabled["uid"].as_str().unwrap();
    let id = uid.strip_prefix("grant-").unwrap();
    switch(&case.stores, true).await;

    let granted = running(&case, "4.0.0").await;
    assert_eq!(
        Some("stat"),
        priority(&case, &granted).await.as_deref(),
        "the grant lets the priority apply"
    );
    let (status, history) = case
        .get(&format!("/work_plan_execution/{granted}/history"))
        .await;
    assert_eq!(StatusCode::OK, status, "{history}");
    let applied: Vec<&Value> = history
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["change"]["priority"]["code_string"] == "stat")
        .collect();
    assert_eq!(1, applied.len(), "{history}");
    assert_eq!(
        format!("ferrotask.eu::automation_grant.{id}"),
        applied[0]["authorisation"].as_str().unwrap(),
        "the applied priority records the grant: {history}"
    );
    assert_eq!(0, pending(&case, &granted).await);

    let ungranted = running(&case, "4.1.0").await;
    assert_eq!(
        None,
        priority(&case, &ungranted).await,
        "without a grant the priority waits"
    );
    assert_eq!(
        1,
        pending(&case, &ungranted).await,
        "without a grant the priority is proposed"
    );
}

/// The pending priority proposals of `execution`.
async fn pending(case: &Case, execution: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM proposal WHERE execution_id = $1::uuid \
         AND proposal_state = 'pending' AND record ->> 'kind' = 'priority'",
    )
    .bind(execution)
    .fetch_one(case.stores.owner.pool())
    .await
    .unwrap()
}
