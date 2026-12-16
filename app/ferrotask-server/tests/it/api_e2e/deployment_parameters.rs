// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A work plan's deployment is refused when it is written with a parameter
//! value the plan refuses, as `create_execution` would refuse it (the
//! FerroHEALTH governance profile, "Deployments"; PROC 2.0.0 draft,
//! "Errors and refusal codes").

use super::*;

use reqwest::{Method, StatusCode};
use serde_json::json;

// NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-PARAMETER answers a parameter that is missing, unknown or ill-typed, and the deployment is not written.
#[tokio::test]
async fn a_deployment_stating_a_value_the_plan_refuses_is_not_written() {
    const CASE: &str = "a_deployment_stating_a_value_the_plan_refuses_is_not_written";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(refused())).await;
}

/// The work plan at `version` with the `Integer` parameter `rate`.
fn rated(version: &str) -> Value {
    let mut plan = work_plan(version, "API rated");
    plan["context"] = json!([{
        "_type": "PARAMETER_VARIABLE",
        "name": "rate",
        "type": "Integer",
        "patient_derived": false,
        "is_mandatory": true
    }]);
    plan
}

/// The deployment of `rated ("1.0.0")` stating `rate` as `value`, or the
/// parameter `name` when it is not `rate`.
fn stating(name: &str, value: &Value) -> Value {
    let mut deployment = deploy("1.0.0");
    deployment["parameters"] = json!([{"_type": "NAMED_VALUE", "name": name, "value": value}]);
    deployment
}

/// Asserts that `answer` is the refusal of a parameter value.
fn assert_parameter_refused((status, _, refused): &(StatusCode, Option<String>, Value)) {
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, *status, "{refused}");
    assert_eq!("P-PARAMETER", code(refused), "{refused}");
}

async fn refused() {
    let case = Box::pin(case()).await;
    let (status, loaded) = case.post("/definition", &rated("1.0.0")).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    let post = |body: Value| {
        let case = &case;
        async move {
            send(
                case,
                &case.base,
                (Method::POST, "/deployment"),
                (None, None),
                Some(&body),
            )
            .await
        }
    };
    for (what, body) in [
        ("undeclared", stating("flow", &json!(5))),
        ("ill-typed", stating("rate", &json!("VALUE-NOT-AN-INTEGER"))),
    ] {
        let answer = post(body).await;
        assert_parameter_refused(&answer);
        assert!(
            !answer.2.to_string().contains("VALUE-NOT-AN-INTEGER"),
            "{what}: the refusal never repeats the value"
        );
    }
    // NOTE: CDS 3.0.0 draft, "NAMED_VALUE class": `value` is 1..1, so the body reader refuses a parameter stated with no value before the plan is read.
    let (status, _, unread) = post(stating("rate", &Value::Null)).await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{unread}");
    assert_eq!("P-REQUEST", code(&unread), "{unread}");
    let (status, refused) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(
        "P-NOT-DEPLOYABLE",
        code(&refused),
        "{status}: no refused deployment was written"
    );

    let (status, tag, deployed) = post(stating("rate", &json!(5))).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    let id = deployed["uid"].as_str().unwrap().to_owned();
    let answer = send(
        &case,
        &case.base,
        (Method::PUT, &format!("/deployment/{id}")),
        (tag.as_deref(), None),
        Some(&stating("rate", &json!(true))),
    )
    .await;
    assert_parameter_refused(&answer);
    let (status, kept, _) = send(
        &case,
        &case.base,
        (Method::GET, &format!("/deployment/{id}")),
        (None, None),
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status);
    assert_eq!(tag, kept, "the refused version is not written");
}
