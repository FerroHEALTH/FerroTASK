// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a person commits through the API, at a CDR no engine commit has
//! reached (#1505): the deployment of the plan registers the query the
//! commit asks first, and a start registers it again.

use super::*;

use ferrotask_cdr::commit::point;
use ferrotask_server::hooks::catalog::StoreCatalog;
use ferrotask_server::registration;

/// A case whose [`work_plan`] is loaded, approved and deployed.
async fn deployed_plan() -> Case {
    let case = Box::pin(case()).await;
    let (status, loaded) = case
        .post("/definition", &work_plan("1.0.0", "API note"))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    case.deployed("1.0.0").await;
    case
}

// NOTE: docs/architecture.md section 9.4: every commit asks the CDR for its commit key by a stored query first.
#[tokio::test]
async fn a_person_commits_where_no_engine_commit_ran_before() {
    const CASE: &str = "a_person_commits_where_no_engine_commit_ran_before";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(first_commit())).await;
}

async fn first_commit() {
    let case = Box::pin(deployed_plan()).await;
    let mut composition = Value::Null;
    crate::commit_e2e::template_shaped(&adapter(&case.cdr), |example| {
        composition = example.clone();
        example
    })
    .await;

    let (status, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    let (record, state) = item(&case, execution, "record").await;
    assert_eq!("available", state);

    let task = format!("/task_execution/{record}");
    for body in [
        json!({"transition": "commence"}),
        json!({"transition": "finish", "composition": composition}),
    ] {
        let tag = case.tag(&task).await;
        let (status, moved, _) = call(
            &case,
            &case.base,
            reqwest::Method::POST,
            &format!("{task}/transition"),
            Some(&tag),
            Some(&body),
        )
        .await;
        assert_eq!(StatusCode::CREATED, status, "{moved}");
    }
    let (_, state) = item(&case, execution, "record").await;
    assert_eq!("completed", state);

    let held: Value = case
        .client
        .post(format!("{}/query/aql", case.cdr.base_url()))
        .json(&json!({"q": format!(
            "SELECT c/uid/value FROM EHR e[ehr_id/value='{}'] CONTAINS COMPOSITION c",
            case.ehr_id
        )}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        Some(1),
        held["rows"].as_array().map(Vec::len),
        "the CDR holds the one composition the person wrote"
    );
}

#[tokio::test]
async fn a_start_registers_the_query_the_commits_of_a_deployed_plan_ask_first() {
    if !admitted("a_start_registers_the_query_the_commits_of_a_deployed_plan_ask_first") {
        return;
    }
    let case = Box::pin(deployed_plan()).await;
    let catalog = StoreCatalog::new(case.stores.application.clone(), Keyring::default());
    let queries = registration::deployed(&case.stores.application, &catalog)
        .await
        .unwrap();
    assert!(
        queries.contains(&point::key_query()),
        "the key query is among those a start registers: {queries:?}"
    );
}
