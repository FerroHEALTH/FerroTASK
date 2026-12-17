// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A work plan execution starts only through a live deployment of its
//! definition, and takes its parameter values and data category from it
//! (the FerroHEALTH governance profile, "Deployments").

use super::*;

use reqwest::{Method, StatusCode};
use serde_json::json;

// NOTE: FerroHEALTH governance profile, "Deployments": a work plan definition is used through a deployment, and with none P-NOT-DEPLOYABLE answers.
#[tokio::test]
async fn an_execution_of_a_definition_with_no_deployment_is_refused() {
    const CASE: &str = "an_execution_of_a_definition_with_no_deployment_is_refused";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(undeployed())).await;
}

// NOTE: FerroHEALTH governance profile, "Deployments": the execution takes the deployment's parameter values and is retained as its data category.
#[tokio::test]
async fn an_execution_takes_its_parameters_and_data_category_from_its_deployment() {
    const CASE: &str = "an_execution_takes_its_parameters_and_data_category_from_its_deployment";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(parameterised())).await;
}

// NOTE: FerroHEALTH governance profile, "Deployments": a withdrawn deployment serves nothing new, and an execution it started runs on.
#[tokio::test]
async fn withdrawing_a_deployment_stops_new_executions_while_running_ones_continue() {
    const CASE: &str = "withdrawing_a_deployment_stops_new_executions_while_running_ones_continue";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(withdrawn())).await;
}

// NOTE: PROC 2.0.0 draft, "Running executions and new definition versions": the new execution starts from its beginning, so it takes its parameters as create_execution does, from the request and then the deployment.
#[tokio::test]
async fn a_replacement_takes_its_parameters_from_the_request_and_the_deployment() {
    const CASE: &str = "a_replacement_takes_its_parameters_from_the_request_and_the_deployment";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(replaced())).await;
}

/// The work plan at `version` with the mandatory parameter `surgery` its
/// timeline origin reads.
fn scheduled(version: &str) -> Value {
    let mut plan = work_plan(version, "API deployed");
    plan["context"] = json!([{
        "_type": "PARAMETER_VARIABLE",
        "name": "surgery",
        "type": "Iso8601_date_time",
        "patient_derived": false,
        "is_mandatory": true
    }]);
    plan["timeline_origin"] = json!({
        "_type": "CONTEXT_EXPRESSION",
        "expression": "surgery",
        "type": "Iso8601_date_time"
    });
    plan
}

/// Loads and approves `plan`.
async fn loaded(case: &Case, plan: &Value) {
    let (status, loaded) = case.post("/definition", plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
}

async fn undeployed() {
    let case = Box::pin(case()).await;
    loaded(&case, &work_plan("1.0.0", "API undeployed")).await;
    let (_, before) = case.get("/work_plan_execution").await;
    let (status, refused) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");
    assert_eq!("P-NOT-DEPLOYABLE", code(&refused), "{refused}");
    let (_, after) = case.get("/work_plan_execution").await;
    assert_eq!(before, after, "the refusal starts no execution");
}

async fn parameterised() {
    let case = Box::pin(case()).await;
    loaded(&case, &scheduled("1.0.0")).await;
    let mut deployment = deploy("1.0.0");
    deployment["parameters"] = json!([{
        "_type": "NAMED_VALUE",
        "name": "surgery",
        "value": {"_type": "Iso8601_date_time", "value": "2027-01-05T08:00:00"}
    }]);
    deployment["data_category"] = json!({"terminology_id": "local", "code_string": "surgical"});
    let (status, deployed) = case.post("/deployment", &deployment).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    let (status, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(
        StatusCode::CREATED,
        status,
        "the deployment supplies the mandatory parameter: {created}"
    );
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    let (status, read) = case.get(&format!("/work_plan_execution/{execution}")).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!(
        "2027-01-05T08:00:00+01:00", read["timeline_origin"]["value"],
        "the deployed parameter value"
    );
    let recorded: (i32, String) = sqlx::query_as(
        "SELECT deployment_version, data_category FROM work_plan_execution WHERE execution_id = $1::uuid",
    )
    .bind(&execution)
    .fetch_one(case.stores.owner.pool())
    .await
    .unwrap();
    assert_eq!((1, String::from("local|surgical")), recorded);
    let categories: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT data_category FROM history WHERE instance_id = $1::uuid",
    )
    .bind(&execution)
    .fetch_all(case.stores.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        vec![String::from("local|surgical")],
        categories,
        "every event is retained as the deployment's data category"
    );
}

async fn withdrawn() {
    let case = Box::pin(case()).await;
    loaded(&case, &work_plan("1.0.0", "API withdrawn")).await;
    let none = (None, None);
    let (status, tag, deployed) = send(
        &case,
        &case.base,
        (Method::POST, "/deployment"),
        none,
        Some(&deploy("1.0.0")),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    let (status, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let running = created["uid"].as_str().unwrap().to_owned();
    let id = deployed["uid"].as_str().unwrap();
    let (status, _, withdrawal) = send(
        &case,
        &case.base,
        (Method::DELETE, &format!("/deployment/{id}::ferrotask::1")),
        (tag.as_deref(), None),
        None,
    )
    .await;
    assert_eq!(StatusCode::NO_CONTENT, status, "{withdrawal}");
    let (status, refused) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");
    assert_eq!("P-NOT-DEPLOYABLE", code(&refused), "{refused}");
    let tag = case.tag(&format!("/work_plan_execution/{running}")).await;
    let (status, activated) = case.activate(&running, &tag).await;
    assert_eq!(
        StatusCode::CREATED,
        status,
        "the running execution continues: {activated}"
    );
}

/// The `surgery` parameter value `at`, as a request supplies it.
fn surgery(at: &str) -> Value {
    json!([{
        "name": "surgery",
        "type": "Iso8601_date_time",
        "value": {"_type": "Iso8601_date_time", "value": at}
    }])
}

/// Replaces the running execution `old` with one of `scheduled ("1.1.0")`,
/// with `more` in the request.
async fn replace(case: &Case, old: &str, more: Value) -> (StatusCode, Value) {
    let tag = case.tag(&format!("/work_plan_execution/{old}")).await;
    let mut body = json!({
        "definition": {"_type": "DEFINITION_ID", "value": definition_id("1.1.0")},
        "time_zone": "Europe/Amsterdam",
        "replaces": {"_type": "HIER_OBJECT_ID", "value": old}
    });
    for (name, value) in more.as_object().unwrap() {
        body[name] = value.clone();
    }
    let response = case
        .client
        .post(case.url("/work_plan_execution"))
        .header("Prefer", "return=identifier")
        .header("If-Match", &tag)
        .header("openehr-ehr-id", &case.ehr_id)
        .json(&body)
        .send()
        .await
        .unwrap();
    answer(response).await
}

/// Creates and activates an execution of `scheduled ("1.0.0")` with the
/// `surgery` value the request gives, and answers its id.
async fn running(case: &Case) -> String {
    let (status, created) = case
        .create(
            &definition_id("1.0.0"),
            json!({"parameters": surgery("2027-01-04T08:00:00")}),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    execution
}

/// The timeline origin of the replacement `created` once it is activated.
async fn origin(case: &Case, created: &Value) -> Value {
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    let (_, read) = case.get(&format!("/work_plan_execution/{execution}")).await;
    read["timeline_origin"]["value"].clone()
}

async fn replaced() {
    let case = Box::pin(case()).await;
    loaded(&case, &scheduled("1.0.0")).await;
    case.deployed("1.0.0").await;
    let (first, second) = (running(&case).await, running(&case).await);
    loaded(&case, &scheduled("1.1.0")).await;
    let mut deployment = deploy("1.1.0");
    deployment["parameters"] = json!([{
        "_type": "NAMED_VALUE",
        "name": "surgery",
        "value": {"_type": "Iso8601_date_time", "value": "2027-01-06T08:00:00"}
    }]);
    let (status, deployed) = case.post("/deployment", &deployment).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");

    let undeclared = json!([{"name": "flow", "type": "Integer", "value": 5}]);
    let (status, refused) = replace(&case, &first, json!({"parameters": undeclared})).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!("P-PARAMETER", code(&refused), "{refused}");
    let (_, kept) = case.get(&format!("/work_plan_execution/{first}")).await;
    assert_eq!("active", kept["status"], "the refusal ends nothing");

    let (status, created) = replace(&case, &first, json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    assert_eq!(
        "2027-01-06T08:00:00+01:00",
        origin(&case, &created).await,
        "the deployment's value"
    );
    let given = json!({"parameters": surgery("2027-01-07T08:00:00")});
    let (status, created) = replace(&case, &second, given).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    assert_eq!(
        "2027-01-07T08:00:00+01:00",
        origin(&case, &created).await,
        "the request's value before the deployment's"
    );
}
