// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The change set and choice journeys over the ITS-REST binding, on the
//! harness of [`crate::api_e2e`]: a `CHANGE_SET` applied all or none and
//! kept, and a branch chosen and a proposal decided (PROC 2.0.0 draft,
//! "REST binding (ITS)", rules R1 and R4).
#![expect(
    clippy::disallowed_types,
    reason = "the API's bodies are read and written as JSON, the wire seam"
)]

use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::api_e2e::{answer, approve, call, case, code, definition_id, item, work_plan};
use crate::settings_e2e::{admitted, deviates_on_ehrbase};
use ferrotask_server::api::BASE;

#[tokio::test]
async fn a_change_set_applies_every_member_or_none_and_is_kept() {
    const CASE: &str = "a_change_set_applies_every_member_or_none_and_is_kept";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(change_sets())).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each change set where it is applied"
)]
async fn change_sets() {
    use reqwest::Method;
    let case = Box::pin(case()).await;
    let mut plan = work_plan("2.0.0", "API note");
    let members = plan["plans"][0]["body"]["members"].as_array_mut().unwrap();
    members.reverse();
    let (_, loaded) = case.post("/definition", &plan).await;
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    case.deployed("2.0.0").await;
    let (_, loaded) = case
        .post("/definition", &work_plan("1.0.0", "API note"))
        .await;
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    case.deployed("1.0.0").await;
    let base = case.base.clone();
    let creation = |version: &str| {
        json!({"change": {
            "_type": "CREATE_WORK_PLAN_EXECUTION",
            "definition": {"_type": "DEFINITION_ID", "value": definition_id(version)},
            "subject": case.subject(),
            "time_zone": "Europe/Amsterdam"
        }})
    };

    let (status, refused) = case.post("/change_set", &json!({"members": []})).await;
    assert_eq!(
        (StatusCode::BAD_REQUEST, "P-REQUEST"),
        (status, code(&refused)),
        "CHANGE_SET.members is a non-empty list: {refused}"
    );
    let (status, refused) = case
        .post(
            "/change_set",
            &json!({"members": [creation("1.0.0")], "actor": case.subject()}),
        )
        .await;
    assert_eq!(
        StatusCode::UNPROCESSABLE_ENTITY,
        status,
        "the service assigns the actor: {refused}"
    );
    let (status, made) = case
        .post(
            "/change_set",
            &json!({"members": [creation("2.0.0"), creation("1.0.0")]}),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{made}");
    let set = made["uid"]["value"].as_str().unwrap().to_owned();
    let results: Vec<String> = made["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|member| member["result"]["value"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(2, results.len(), "{made}");
    let (status, kept) = case.get(&format!("/change_set/{set}")).await;
    assert_eq!((StatusCode::OK, &made), (status, &kept));
    let (status, _) = answer(
        case.client
            .get(format!("{}{BASE}/change_set/{set}", case.outsider))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        StatusCode::NOT_FOUND,
        status,
        "a caller who reads none of its members"
    );

    let (coordinated, committing) = (results[0].clone(), results[1].clone());
    for execution in [&coordinated, &committing] {
        let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
        let (status, _) = case.activate(execution, &tag).await;
        assert_eq!(StatusCode::CREATED, status);
    }
    let (review, _) = item(&case, &coordinated, "review").await;
    let (record, _) = item(&case, &committing, "record").await;
    let review_tag = case.tag(&format!("/task_execution/{review}")).await;
    let record_tag = case.tag(&format!("/task_execution/{record}")).await;
    let allocation = |task: &str, tag: &str| {
        json!({
            "target": {"_type": "HIER_OBJECT_ID", "value": task},
            "preceding_version": tag,
            "change": {"_type": "UPDATE_ALLOCATION", "kind": "claimed"}
        })
    };
    let (_, before) = case.get("/work_plan_execution").await;
    let (status, refused) = case
        .post(
            "/change_set",
            &json!({"members": [creation("2.0.0"), allocation(&review, &review_tag), allocation(&record, &record_tag)]}),
        )
        .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    assert_eq!("P-COORDINATION", code(&refused), "{refused}");
    assert_eq!(json!(["/members/2"]), refused["violations"]);
    let (_, after) = case.get("/work_plan_execution").await;
    assert_eq!(
        before, after,
        "a refused change set applies none of its members"
    );
    assert_eq!(
        review_tag,
        case.tag(&format!("/task_execution/{review}")).await
    );

    let (status, refused) = case
        .post(
            "/change_set",
            &json!({"members": [allocation(&review, &review_tag), allocation(&review, &review_tag)]}),
        )
        .await;
    assert_eq!(
        StatusCode::UNPROCESSABLE_ENTITY,
        status,
        "a task named twice: {refused}"
    );
    let (status, claimed) = case
        .post(
            "/change_set",
            &json!({"members": [allocation(&review, &review_tag)]}),
        )
        .await;
    assert_eq!(StatusCode::CREATED, status, "{claimed}");
    let event = claimed["members"][0]["result"]["value"].as_str().unwrap();
    assert!(event.starts_with(&format!("{coordinated}::")), "{claimed}");
    let (status, stale) = case
        .post(
            "/change_set",
            &json!({"members": [allocation(&review, &review_tag)]}),
        )
        .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status, "{stale}");
    let tag = case.tag(&format!("/task_execution/{review}")).await;
    let (status, moved, _) = call(
        &case,
        &base,
        Method::POST,
        "/change_set",
        None,
        Some(&json!({"members": [{
            "target": {"_type": "HIER_OBJECT_ID", "value": review},
            "preceding_version": tag,
            "change": {"_type": "UPDATE_TASK_TRANSITION", "transition": "commence"}
        }]})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{moved}");
    let (_, task) = case.get(&format!("/task_execution/{review}")).await;
    assert_eq!("underway", task["state"], "{task}");
}

/// A work plan at `version` whose body is one choice group `pick` of
/// `kind`, between a `big` branch guarded by `target_volume > 100` and a
/// `small` default, on a patient-derived parameter.
fn choosing(version: &str, kind: &str) -> Value {
    let mut plan = work_plan(version, "API choice");
    let branch = |id: &str, default: bool| {
        let mut branch = json!({
            "_type": "CHOICE_BRANCH",
            "id": id,
            "is_default": default && kind == "condition",
            "body": {
                "_type": "PERFORMABLE_TASK",
                "id": format!("{id}_task"),
                "archetype_node_id": "id12",
                "name": {"_type": "DV_TEXT", "value": id},
                "required": true
            }
        });
        if kind == "condition" && !default {
            branch["condition"] = json!({
                "_type": "CONTEXT_EXPRESSION",
                "expression": "target_volume > 100",
                "type": "Boolean"
            });
        }
        branch
    };
    plan["context"] = json!([{
        "_type": "PARAMETER_VARIABLE",
        "name": "target_volume",
        "type": "Integer",
        "patient_derived": true,
        "is_mandatory": true
    }]);
    plan["plans"][0]["body"]["members"] = json!([{
        "_type": "CHOICE_GROUP",
        "id": "pick",
        "archetype_node_id": "id13",
        "name": {"_type": "DV_TEXT", "value": "pick"},
        "required": true,
        "choice_kind": kind,
        "branches": [branch("big", false), branch("small", true)],
        "override": "prohibited",
        "confirmation": "required"
    }]);
    plan
}

#[tokio::test]
async fn a_branch_is_chosen_and_a_proposal_decided_on_the_binding() {
    const CASE: &str = "a_branch_is_chosen_and_a_proposal_decided_on_the_binding";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(choices())).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each decision where it is made"
)]
async fn choices() {
    use reqwest::Method;
    let case = Box::pin(case()).await;
    let base = case.base.clone();
    let volume = json!([{"name": "target_volume", "type": "Integer", "value": 500}]);
    let mut executions = Vec::new();
    for (version, kind) in [("3.0.0", "condition"), ("3.1.0", "performer")] {
        let (status, loaded) = case.post("/definition", &choosing(version, kind)).await;
        assert_eq!(StatusCode::CREATED, status, "{loaded}");
        approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
        case.deployed(version).await;
        let (status, created) = case
            .create(&definition_id(version), json!({"parameters": volume}))
            .await;
        assert_eq!(StatusCode::CREATED, status, "{created}");
        let execution = created["uid"].as_str().unwrap().to_owned();
        let tag = case.tag(&format!("/work_plan_execution/{execution}")).await;
        let (status, activated) = case.activate(&execution, &tag).await;
        assert_eq!(StatusCode::CREATED, status, "{activated}");
        executions.push(execution);
    }

    let proposal: String = sqlx::query_scalar(
        "SELECT proposal_id FROM proposal WHERE execution_id = $1::uuid AND proposal_state = 'pending'",
    )
    .bind(&executions[0])
    .fetch_one(case.stores.owner.pool())
    .await
    .unwrap();
    let path = format!("/proposal/{proposal}");
    let (status, read, tag) = call(&case, &base, Method::GET, &path, None, None).await;
    assert_eq!(
        (StatusCode::OK, "pending"),
        (status, read["state"].as_str().unwrap()),
        "{read}"
    );
    let tag = tag.unwrap();
    let decision = format!("{path}/decision");
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &decision,
        None,
        Some(&json!({"state": "confirmed"})),
    )
    .await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "If-Match is required: {refused}"
    );
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &decision,
        Some(&tag),
        Some(&json!({"state": "withdrawn"})),
    )
    .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let (status, confirmed, _) = call(
        &case,
        &base,
        Method::POST,
        &decision,
        Some(&tag),
        Some(&json!({"state": "confirmed"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{confirmed}");
    assert_eq!("confirmed", confirmed["state"], "{confirmed}");
    let tag = case.tag(&path).await;
    let (status, again, _) = call(
        &case,
        &base,
        Method::POST,
        &decision,
        Some(&tag),
        Some(&json!({"state": "rejected"})),
    )
    .await;
    assert_eq!(StatusCode::CONFLICT, status, "{again}");
    assert_eq!("P-NOT-PENDING", code(&again), "{again}");
    let (_, chosen) = item(&case, &executions[0], "big_task").await;
    assert_ne!("planned", chosen, "the confirmed branch is reached");

    let (pick, _) = item(&case, &executions[1], "pick").await;
    let group = format!("/group_execution/{pick}");
    let scope = case.tag(&group).await;
    let choice = format!("{group}/branch_choice");
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &choice,
        Some(&scope),
        Some(&json!({"branch_id": "nowhere"})),
    )
    .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let (status, made, _) = call(
        &case,
        &base,
        Method::POST,
        &choice,
        Some(&scope),
        Some(&json!({"branch_id": "small"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{made}");
    assert_eq!("small", made["chosen_branch"], "{made}");
    let (status, _, _) = call(
        &case,
        &base,
        Method::POST,
        &choice,
        Some(&scope),
        Some(&json!({"branch_id": "big"})),
    )
    .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status, "a stale scope tag");
}
