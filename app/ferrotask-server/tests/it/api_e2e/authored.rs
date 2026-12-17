// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The work plan the console's authoring form writes
//! (`app/ferrotask-console/tests/fixtures/authored_work_plan.json`, which
//! the console's own test holds equal to what its form sends) through the
//! dry run, the load and an execution: it is valid (PROC 2.0.0 draft,
//! `validate_definition`), it loads with its author, and once approved and
//! deployed it runs, its first task available (`docs/architecture.md`
//! section 12). The definitions that use every construct of the forms are
//! valid and load too.

use super::*;

use reqwest::StatusCode;
use serde_json::json;

/// The work plan the console's form writes.
const AUTHORED: &str =
    include_str!("../../../../ferrotask-console/tests/fixtures/authored_work_plan.json");

/// Its complete identifier.
const AUTHORED_ID: &str = "org.example.hospital::openEHR-PROC-WORK_PLAN.authored_round.v1.0.0-rc.1";

#[tokio::test]
async fn a_work_plan_the_console_authors_is_valid_and_runs() {
    const CASE: &str = "a_work_plan_the_console_authors_is_valid_and_runs";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(authored_through_the_api())).await;
}

async fn authored_through_the_api() {
    let case = Box::pin(case()).await;
    let plan: Value = serde_json::from_str(AUTHORED).unwrap();

    let (status, report) = case.post("/definition?dry_run=true", &plan).await;
    assert_eq!(StatusCode::OK, status, "{report}");
    assert_eq!(
        json!({"_type": "VALIDATION_REPORT"}),
        report,
        "the dry run refuses nothing"
    );

    let (status, loaded) = case.post("/definition", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    assert_eq!(json!(["Synthetic Author"]), loaded["authors"]);
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &hash).await;
    let deployment = json!({
        "_type": "DEPLOYMENT",
        "definition": AUTHORED_ID,
        "data_category": {"terminology_id": "local", "code_string": "default"}
    });
    let (status, deployed) = case.post("/deployment", &deployment).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");

    let (status, created) = case.create(AUTHORED_ID, json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    let (status, read) = case.tree(&execution).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!("active", read["work_plan_execution"]["status"]);
    let record = read["item_executions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["item_id"] == "record")
        .unwrap()["uid"]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, task) = answer(
        case.client
            .get(case.url(&format!("/task_execution/{record}")))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{task}");
    assert_eq!("available", task["state"], "the authored plan runs");
}

/// The decision module, the work plan and the task definition that use
/// every construct of the console's forms, as the console's own test holds
/// its forms to send them; the module imports the notes module and the plan
/// calls it.
const EVERY: [&str; 3] = [
    include_str!(
        "../../../../ferrotask-console/tests/fixtures/every_construct_decision_module.json"
    ),
    include_str!("../../../../ferrotask-console/tests/fixtures/every_construct_work_plan.json"),
    include_str!(
        "../../../../ferrotask-console/tests/fixtures/every_construct_task_definition.json"
    ),
];

#[tokio::test]
async fn definitions_using_every_construct_of_the_forms_are_valid_and_load() {
    const CASE: &str = "definitions_using_every_construct_of_the_forms_are_valid_and_load";
    if !admitted(CASE) {
        return;
    }
    Box::pin(every_construct_through_the_api()).await;
}

async fn every_construct_through_the_api() {
    let case = Box::pin(case()).await;
    let module: Value = serde_json::from_str(&crate::evaluation_e2e::module()).unwrap();
    let (status, loaded) = case.post("/definition", &module).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    for text in EVERY {
        let definition: Value = serde_json::from_str(text).unwrap();
        let (status, report) = case.post("/definition?dry_run=true", &definition).await;
        assert_eq!(StatusCode::OK, status, "{report}");
        assert_eq!(
            json!({"_type": "VALIDATION_REPORT"}),
            report,
            "the dry run refuses nothing"
        );
        let (status, loaded) = case.post("/definition", &definition).await;
        assert_eq!(StatusCode::CREATED, status, "{loaded}");
        assert_eq!(json!(["Synthetic Author"]), loaded["authors"]);
        let id = definition
            .get("definition_id")
            .unwrap_or_else(|| &definition["id"]);
        assert_eq!(id["value"], loaded["declared_id"]);
    }
}
