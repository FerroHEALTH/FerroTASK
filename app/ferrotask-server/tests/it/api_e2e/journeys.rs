// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A work plan through the REST API, and the timeline origin its activation
//! evaluates.

use super::*;

use reqwest::StatusCode;
use serde_json::json;

#[tokio::test]
async fn a_work_plan_runs_through_the_rest_api() {
    const CASE: &str = "a_work_plan_runs_through_the_rest_api";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(through_the_api())).await;
}

#[tokio::test]
async fn activation_evaluates_the_definitions_timeline_origin() {
    const CASE: &str = "activation_evaluates_the_definitions_timeline_origin";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(origin_through_the_api())).await;
}

#[tokio::test]
async fn a_deployment_and_its_definition_name_the_task_no_lane_starts() {
    const CASE: &str = "a_deployment_and_its_definition_name_the_task_no_lane_starts";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(unstarted_is_named())).await;
}

async fn unstarted_is_named() {
    let case = Box::pin(case()).await;
    let mut plan = work_plan("1.0.0", "API note");
    let mut follow = plan["plans"][0]["body"]["members"][1].clone();
    follow["_type"] = json!("SUB_PLAN_TASK");
    follow["id"] = json!("follow");
    follow["archetype_node_id"] = json!("id12");
    follow["name"]["value"] = json!("follow");
    follow["target_plan"] = json!("p2");
    let mut second = plan["plans"][0].clone();
    second["id"] = json!("p2");
    second["archetype_node_id"] = json!("id20");
    let body = second["body"].as_object_mut().unwrap();
    body.insert("id".to_owned(), json!("body2"));
    body.insert("archetype_node_id".to_owned(), json!("id21"));
    body.remove("discretionary_items");
    let mut call = follow.clone();
    call["_type"] = json!("PERFORMABLE_TASK");
    call["id"] = json!("call");
    call["archetype_node_id"] = json!("id22");
    call["name"]["value"] = json!("call");
    call.as_object_mut().unwrap().remove("target_plan");
    body.insert("members".to_owned(), json!([call]));
    plan["plans"][0]["body"]["members"]
        .as_array_mut()
        .unwrap()
        .push(follow);
    plan["plans"].as_array_mut().unwrap().push(second);
    let named = json!([{"path": "/plans/0/body/members/2", "class": "SUB_PLAN_TASK"}]);

    let (status, loaded) = case.post("/definition", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    assert_eq!(named, loaded["not_started"], "{loaded}");
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    let deployed = case.deployed("1.0.0").await;
    assert_eq!(named, deployed["not_started"], "{deployed}");
    let (status, read) = case
        .get(&format!(
            "/deployment/{}",
            deployed["uid"].as_str().unwrap()
        ))
        .await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!(named, read["not_started"], "{read}");
}

async fn origin_through_the_api() {
    let case = Box::pin(case()).await;
    let mut plan = work_plan("1.0.0", "API note");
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
    let (status, loaded) = case.post("/definition", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    approve(&case.stores, &hash).await;
    let (status, deployed) = case.post("/deployment", &deploy("1.0.0")).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    let parameters = json!([{
        "name": "surgery",
        "type": "Iso8601_date_time",
        "value": {"_type": "Iso8601_date_time", "value": "2027-01-05T08:00:00"}
    }]);
    let (status, created) = case
        .create(&definition_id("1.0.0"), json!({"parameters": parameters}))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, activated) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status, "{activated}");
    let (status, read) = case.get(&format!("/work_plan_execution/{execution}")).await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert_eq!(
        "2027-01-05T08:00:00+01:00", read["timeline_origin"]["value"],
        "the definition's origin in the execution's zone, not the activation time"
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each operation where it happens"
)]
async fn through_the_api() {
    let case = Box::pin(case()).await;

    let (status, refused) = case
        .post("/definition?dry_run=true", &json!({"_type": "WORK_PLAN"}))
        .await;
    assert_eq!(StatusCode::OK, status);
    assert_ne!(
        Some(0),
        refused["refusals"].as_array().map(Vec::len),
        "{refused}"
    );

    let plan = work_plan("1.0.0", "API note");
    let (status, loaded) = case.post("/definition", &plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let hash = loaded["content_hash"].as_str().unwrap().to_owned();
    assert_eq!("draft", loaded["approval_state"]);
    assert_eq!(json!(["author"]), loaded["authors"]);
    let (status, again) = case.post("/definition", &plan).await;
    assert_eq!(
        (StatusCode::OK, hash.as_str()),
        (status, again["content_hash"].as_str().unwrap())
    );
    let (status, taken) = case.post("/definition", &work_plan("1.0.0", "Other")).await;
    assert_eq!(StatusCode::CONFLICT, status);
    assert_eq!("P-IDENTIFIER", code(&taken), "{taken}");

    // NOTE: PROC 2.0.0 draft, "Approval and publication": a published definition loads with its digest, a signature and an approval, and runs only under an approval of that digest.
    let released = published(
        "org.example.hospital::openEHR-PROC-WORK_PLAN.api_released.v1.0.0",
        "00",
    );
    let (status, loaded) = case.post("/definition", &released).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    let (status, refused) = case
        .create(
            "org.example.hospital::openEHR-PROC-WORK_PLAN.api_released.v1.0.0",
            json!({}),
        )
        .await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");
    assert_eq!("P-NOT-APPROVED", code(&refused), "{refused}");

    // NOTE: PROC 2.0.0 draft, "Approval and publication": a signature no trusted key verifies is refused by its CDS load code, in the dry run and the load alike.
    let stranger = Signer::new("org.example.elsewhere").unwrap();
    let untrusted = published_by(
        &stranger,
        "org.example.hospital::openEHR-PROC-WORK_PLAN.api_untrusted.v1.0.0",
        "00",
    );
    let (status, report) = case.post("/definition?dry_run=true", &untrusted).await;
    assert_eq!(StatusCode::OK, status, "{report}");
    let coded = &report["refusals"][0]["defining_code"];
    assert_eq!(
        (json!("openehr_cds"), json!("L-SIGNATURE-SIGNER")),
        (
            coded["terminology_id"]["value"].clone(),
            coded["code_string"].clone()
        ),
        "{report}"
    );
    assert_eq!(
        1,
        report["refusals"].as_array().map_or(0, Vec::len),
        "{report}"
    );
    assert_eq!(json!(["/authentication/signatures/0"]), report["pointers"]);
    let (status, refused) = case.post("/definition", &untrusted).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!(
        json!([{"terminology": "openehr_cds", "code": "L-SIGNATURE-SIGNER"}]),
        refused["codes"],
        "{refused}"
    );
    let (status, read) = case
        .get(&format!("/definition/{}", definition_id("1.0.0")))
        .await;
    assert_eq!(StatusCode::OK, status);
    assert_eq!("WORK_PLAN", read["definition"]["_type"]);

    let (status, unready) = case.post("/deployment", &deploy("1.0.0")).await;
    assert_eq!(StatusCode::CONFLICT, status, "{unready}");
    approve(&case.stores, &hash).await;
    let mut undeclared = deploy("1.0.0");
    undeclared["confirming_role"] = json!("nurse");
    let (status, refused) = case.post("/deployment", &undeclared).await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{refused}");
    let mut misplaced = deploy("1.0.0");
    misplaced["language"] = json!("nl");
    let (status, refused) = case.post("/deployment", &misplaced).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!("L-DEPLOYMENT-MEMBER", code(&refused), "{refused}");
    let (status, deployed) = case.post("/deployment", &deploy("1.0.0")).await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    assert_eq!(1, deployed["version"]);
    assert_eq!(NURSE, deployed["deployment"]["deployed_by"], "{deployed}");
    let history = format!("/deployment/{}/history", deployed["uid"].as_str().unwrap());
    let (status, history) = answer(case.client.get(case.url(&history)).send().await.unwrap()).await;
    assert_eq!(StatusCode::OK, status, "{history}");
    assert_eq!("REVISION_HISTORY", history["_type"], "{history}");
    assert!(
        history["items"][0]["version_id"]["value"]
            .as_str()
            .unwrap()
            .ends_with("::ferrotask::1"),
        "{history}"
    );

    let (status, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    assert_eq!(StatusCode::CREATED, status, "{created}");
    let execution = created["uid"].as_str().unwrap().to_owned();
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, _) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CREATED, status);
    let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
    let (status, again) = case.activate(&execution, &tag).await;
    assert_eq!(StatusCode::CONFLICT, status, "{again}");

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

    let task = case
        .client
        .get(case.url(&format!("/task_execution/{record}")))
        .send()
        .await
        .unwrap();
    let etag = task
        .headers()
        .get("etag")
        .map(|tag| tag.to_str().unwrap().to_owned());
    let (status, task) = answer(task).await;
    assert_eq!(StatusCode::OK, status, "{task}");
    let etag = etag.unwrap();
    assert_eq!("available", task["state"]);

    let transition = case.url(&format!("/task_execution/{record}/transition"));
    let missing = case
        .client
        .post(&transition)
        .json(&json!({"transition": "commence"}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::BAD_REQUEST, missing.status());
    let stale = case
        .client
        .post(&transition)
        .header("If-Match", "\"999\"")
        .json(&json!({"transition": "commence"}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::PRECONDITION_FAILED, stale.status());
    let moved = case
        .client
        .post(&transition)
        .header("If-Match", &etag)
        .header("Prefer", "return=representation")
        .json(&json!({"transition": "commence"}))
        .send()
        .await
        .unwrap();
    let new_tag = moved
        .headers()
        .get("etag")
        .map(|tag| tag.to_str().unwrap().to_owned());
    let (status, moved) = answer(moved).await;
    assert_eq!(StatusCode::CREATED, status, "{moved}");
    let new_tag = new_tag.unwrap();
    assert_eq!("underway", moved["state"]);
    assert_ne!(etag, new_tag);
    let replayed = case
        .client
        .post(&transition)
        .header("If-Match", &etag)
        .json(&json!({"transition": "finish"}))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::PRECONDITION_FAILED, replayed.status());

    let (status, history) = case
        .get(&format!("/work_plan_execution/{execution}/history"))
        .await;
    assert_eq!(StatusCode::OK, status);
    let events = history.as_array().unwrap();
    let sequences: Vec<i64> = events
        .iter()
        .map(|event| event["sequence"].as_i64().unwrap())
        .collect();
    assert_eq!(
        (1..=i64::try_from(events.len()).unwrap()).collect::<Vec<_>>(),
        sequences
    );
    assert!(events.iter().any(
        |event| event["_type"] == "TASK_TRANSITION_EVENT" && event["transition"] == "commence"
    ));
    assert!(
        case.records
            .records()
            .iter()
            .any(|record| record.accessor.subject == NURSE),
        "the caller's reads of the patient are recorded in their name"
    );
}
