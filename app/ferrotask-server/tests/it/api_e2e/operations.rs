// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution and task operations on the binding.

use super::*;

use ferrotask_server::api::BASE;
use reqwest::StatusCode;
use serde_json::{Value, json};

/// The `task priority` code `urgent` as a `TASK_EXECUTION.priority` holds it.
fn urgent() -> Value {
    json!({"_type": "Terminology_code", "terminology_id": "openehr", "code_string": "urgent"})
}

fn coded(code: &str) -> Value {
    json!({
        "_type": "DV_CODED_TEXT",
        "value": code,
        "defining_code": {
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": code
        }
    })
}

#[tokio::test]
async fn the_execution_and_task_operations_run_on_the_binding() {
    const CASE: &str = "the_execution_and_task_operations_run_on_the_binding";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(operations())).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each operation where it happens"
)]
async fn operations() {
    use reqwest::Method;
    let case = Box::pin(case()).await;
    let (_, loaded) = case
        .post("/definition", &work_plan("1.0.0", "API note"))
        .await;
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    case.deployed("1.0.0").await;
    let base = case.base.clone();
    let corrector = case.corrector.clone();

    let (_, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    let first = created["uid"].as_str().unwrap().to_owned();
    let path = format!("/work_plan_execution/{first}");
    let tag = case.tag(&path).await;
    let (_, record, _) = call(&case, &base, Method::GET, &path, None, None).await;
    let mut changed = record.clone();
    changed["timeline_origin"] =
        json!({"_type": "Iso8601_date_time", "value": "2027-01-04T08:00:00Z"});
    let (status, _, missing) = call(&case, &base, Method::PUT, &path, None, Some(&changed)).await;
    assert_eq!(
        (StatusCode::BAD_REQUEST, None),
        (status, missing),
        "If-Match is required"
    );
    let mut other = changed.clone();
    other["time_zone"] = json!("Europe/Paris");
    let (status, refused, _) =
        call(&case, &base, Method::PUT, &path, Some(&tag), Some(&other)).await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let (status, updated, _) =
        call(&case, &base, Method::PUT, &path, Some(&tag), Some(&changed)).await;
    assert_eq!(StatusCode::OK, status, "{updated}");
    assert_eq!("2027-01-04T08:00:00Z", updated["timeline_origin"]["value"]);
    let (status, _, _) = call(&case, &base, Method::PUT, &path, Some(&tag), Some(&changed)).await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status, "a stale tag");

    let tag = case.tag(&path).await;
    let (status, _) = case.activate(&first, &tag).await;
    assert_eq!(StatusCode::CREATED, status);
    let status_path = format!("{path}/status");
    let (record, _) = item(&case, &first, "record").await;
    let task = format!("/task_execution/{record}");

    let tag = case.tag(&task).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{task}/allocation"),
        Some(&tag),
        Some(&json!({"kind": "assigned"})),
    )
    .await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "an assignment names its owner: {refused}"
    );
    let (status, claimed, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{task}/allocation"),
        Some(&tag),
        Some(&json!({"kind": "claimed"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{claimed}");
    assert!(claimed["owner"].is_object(), "{claimed}");
    let (status, _, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{task}/allocation"),
        Some(&tag),
        Some(&json!({"kind": "released"})),
    )
    .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status);
    let tag = case.tag(&task).await;
    let (status, set, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"business_status": coded("in_transit")})),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{set}");
    assert_eq!("in_transit", set["business_status"]["value"]);
    let tag = case.tag(&task).await;
    let (status, set, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"priority": coded("urgent")})),
    )
    .await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "TASK_EXECUTION.priority is a Terminology_code, not a DV_CODED_TEXT: {set}"
    );
    // NOTE: CDS 3.0.0 draft master12, Terminology codes and URIs: a CODE_PHRASE and a broken `uri` are refused.
    for wrong in [
        json!({"_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
            "code_string": "urgent"}),
        json!({"_type": "Terminology_code", "terminology_id": "openehr",
            "code_string": "urgent", "uri": "openehr|urgent"}),
    ] {
        let (status, refused, _) = call(
            &case,
            &base,
            Method::PATCH,
            &task,
            Some(&tag),
            Some(&json!({"priority": wrong})),
        )
        .await;
        assert_eq!(StatusCode::BAD_REQUEST, status, "{wrong}: {refused}");
    }
    let (status, set, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"priority": urgent()})),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{set}");
    assert_eq!("urgent", set["priority"]["code_string"]);
    assert_eq!(
        true, set["priority_pinned"],
        "a person's priority is pinned"
    );
    let tag = case.tag(&task).await;
    let (status, cleared, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"priority": null})),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{cleared}");
    assert_eq!(
        Value::Null,
        cleared["priority_pinned"],
        "a null clears the pin"
    );
    let tag = case.tag(&task).await;
    let (status, unchanged, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"priority": null})),
    )
    .await;
    assert_eq!(
        StatusCode::OK,
        status,
        "no pin to clear changes nothing: {unchanged}"
    );
    assert_eq!(cleared, unchanged, "the task is as it was");
    assert_eq!(
        tag,
        case.tag(&task).await,
        "no event, so the entity tag stays"
    );
    let (status, refused, _) = call(
        &case,
        &base,
        Method::PATCH,
        &task,
        Some(&tag),
        Some(&json!({"priority": urgent(), "business_status": coded("in_transit")})),
    )
    .await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "one attribute: {refused}");
    let tag = case.tag(&task).await;
    let new_owner = json!({"kind": "reassigned", "owner": {"_type": "PARTY_SELF", "external_ref": {
        "_type": "PARTY_REF", "namespace": "local", "type": "PERSON",
        "id": {"_type": "GENERIC_ID", "value": "nurse-b", "scheme": "local"}}}});
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{task}/allocation"),
        Some(&tag),
        Some(&new_owner),
    )
    .await;
    assert_eq!(StatusCode::FORBIDDEN, status, "{refused}");
    let (status, reassigned, _) = call(
        &case,
        &corrector,
        Method::POST,
        &format!("{task}/allocation"),
        Some(&tag),
        Some(&new_owner),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{reassigned}");

    let (body, _) = item(&case, &first, "body").await;
    let group = format!("/group_execution/{body}");
    let scope = case.tag(&group).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{group}/discretionary_item"),
        Some(&scope),
        Some(&json!({"item_id": "extra"})),
    )
    .await;
    assert_eq!(
        StatusCode::FORBIDDEN,
        status,
        "a caller without the role: {refused}"
    );
    let (status, refused, _) = call(
        &case,
        &corrector,
        Method::POST,
        &format!("{group}/discretionary_item"),
        Some(&scope),
        Some(&json!({"item_id": "nothing"})),
    )
    .await;
    assert_eq!(StatusCode::UNPROCESSABLE_ENTITY, status, "{refused}");
    let (status, added, _) = call(
        &case,
        &corrector,
        Method::POST,
        &format!("{group}/discretionary_item"),
        Some(&scope),
        Some(&json!({"item_id": "extra"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{added}");
    let (status, _, _) = call(
        &case,
        &corrector,
        Method::POST,
        &format!("{group}/discretionary_item"),
        Some(&scope),
        Some(&json!({"item_id": "extra"})),
    )
    .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status, "a stale scope tag");

    let (status, notified, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{path}/notification"),
        None,
        Some(&json!({"kind": {"_type": "DV_CODED_TEXT", "value": "at1", "defining_code":
            {"_type": "CODE_PHRASE", "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "local"},
            "code_string": "at1"}}})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{notified}");

    let tag = case.tag(&path).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &status_path,
        Some(&tag),
        Some(&json!({"to_status": "planned"})),
    )
    .await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");
    let tag = case.tag(&path).await;
    let (status, suspended, _) = call(
        &case,
        &base,
        Method::POST,
        &status_path,
        Some(&tag),
        Some(&json!({"to_status": "suspended"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{suspended}");
    assert_eq!("suspended", suspended["status"]);
    let tag = case.tag(&path).await;
    let (status, resumed, _) = call(
        &case,
        &base,
        Method::POST,
        &status_path,
        Some(&tag),
        Some(&json!({"to_status": "active"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{resumed}");
    assert_eq!("active", resumed["status"]);

    let tag = case.tag(&path).await;
    let (status, abandoned, _) = call(
        &case,
        &base,
        Method::POST,
        &status_path,
        Some(&tag),
        Some(&json!({"to_status": "abandoned"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{abandoned}");
    let (status, holds) = case.get(&task).await;
    assert_eq!(StatusCode::OK, status);
    let hold: Option<String> =
        sqlx::query_scalar("SELECT hold_id FROM hold WHERE task_execution = $1")
            .bind(&record)
            .fetch_optional(case.stores.owner.pool())
            .await
            .unwrap();
    if let Some(hold) = hold {
        let hold_path = format!("/hold/{hold}");
        let tag = case.tag(&hold_path).await;
        let (status, refused, _) = call(
            &case,
            &base,
            Method::POST,
            &format!("{hold_path}/acknowledgement"),
            Some(&tag),
            None,
        )
        .await;
        assert_eq!(
            StatusCode::FORBIDDEN,
            status,
            "neither owner nor assigner: {refused}"
        );
        let (status, acknowledged, _) = call(
            &case,
            &corrector,
            Method::POST,
            &format!("{hold_path}/acknowledgement"),
            Some(&tag),
            None,
        )
        .await;
        assert_eq!(StatusCode::CREATED, status, "{acknowledged}");
    } else {
        assert_ne!(
            "underway", holds["state"],
            "an unstarted task ends with the execution"
        );
    }
    let tag = case.tag(&task).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        "/task_execution",
        Some(&tag),
        Some(&json!({"retry_of": {"_type": "HIER_OBJECT_ID", "value": record}})),
    )
    .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "the group of the task ended: {refused}"
    );

    let (_, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    let second = created["uid"].as_str().unwrap().to_owned();
    let second_path = format!("/work_plan_execution/{second}");
    let tag = case.tag(&second_path).await;
    let (status, refused, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{second_path}/status"),
        Some(&tag),
        Some(&json!({"to_status": "entered_in_error"})),
    )
    .await;
    assert_eq!(StatusCode::FORBIDDEN, status, "{refused}");
    let (status, marked, _) = call(
        &case,
        &corrector,
        Method::POST,
        &format!("{second_path}/status"),
        Some(&tag),
        Some(&json!({"to_status": "entered_in_error"})),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{marked}");

    let (_, newer) = case
        .post("/definition", &work_plan("1.1.0", "API note"))
        .await;
    approve(&case.stores, newer["content_hash"].as_str().unwrap()).await;
    case.deployed("1.1.0").await;
    let (_, created) = case.create(&definition_id("1.0.0"), json!({})).await;
    let third = created["uid"].as_str().unwrap().to_owned();
    let third_path = format!("/work_plan_execution/{third}");
    let tag = case.tag(&third_path).await;
    let (status, _) = case.activate(&third, &tag).await;
    assert_eq!(StatusCode::CREATED, status);
    let tag = case.tag(&third_path).await;
    let replacing = json!({
        "definition": {"_type": "DEFINITION_ID", "value": definition_id("1.1.0")},
        "time_zone": "Europe/Amsterdam",
        "replaces": {"_type": "HIER_OBJECT_ID", "value": third}
    });
    let (status, replaced) = answer(
        case.client
            .post(format!("{base}{BASE}/work_plan_execution"))
            .header("Prefer", "return=representation")
            .header("If-Match", &tag)
            .header("openehr-ehr-id", &case.ehr_id)
            .json(&replacing)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{replaced}");
    let (_, old) = case.get(&third_path).await;
    assert_eq!("abandoned", old["status"]);
    let tag = case.tag(&third_path).await;
    let (status, _, _) = call(
        &case,
        &base,
        Method::POST,
        &format!("{third_path}/status"),
        Some(&tag),
        Some(&json!({"to_status": "cancelled"})),
    )
    .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "an ended execution is not ended again"
    );

    let (status, listed) = case
        .get("/work_plan_execution?status=abandoned,entered_in_error")
        .await;
    assert_eq!(StatusCode::OK, status, "{listed}");
    let uids: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["uid"]["value"].as_str().unwrap())
        .collect();
    assert!(
        uids.contains(&first.as_str())
            && uids.contains(&second.as_str())
            && !uids.contains(&replaced["uid"].as_str().unwrap_or_default()),
        "{listed}"
    );
    let (status, mine) = case
        .get(&format!(
            "/work_plan_execution?ehr_id={}&fetch=1",
            case.ehr_id
        ))
        .await;
    assert_eq!(
        (StatusCode::OK, 1),
        (status, mine.as_array().unwrap().len()),
        "{mine}"
    );
    let (status, queried) = case
        .get(&format!(
            "/work_plan_execution?status=entered_in_error&ehr_id={}",
            case.ehr_id
        ))
        .await;
    assert_eq!(StatusCode::OK, status, "{queried}");
    assert_eq!(
        json!([second]),
        json!(
            queried
                .as_array()
                .unwrap()
                .iter()
                .map(|record| record["uid"]["value"].clone())
                .collect::<Vec<_>>()
        )
    );
    let (status, refused) = case.get("/work_plan_execution?colour=red").await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{refused}");
    let (status, unseen) = answer(
        case.client
            .get(format!("{}{BASE}/work_plan_execution", case.outsider))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        (StatusCode::OK, json!([])),
        (status, unseen),
        "a caller who reads no EHR lists none"
    );
    let (status, counts) = case
        .get("/work_plan_execution?status=entered_in_error&view=population")
        .await;
    assert_eq!(StatusCode::OK, status, "{counts}");
    assert!(
        counts
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["status"] == "entered_in_error" && row["count"] == 1),
        "{counts}"
    );

    let (_, tree) = case.tree(&first).await;
    let plan = tree["task_plan_executions"][0]["uid"]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, read, tag) = call(
        &case,
        &base,
        Method::GET,
        &format!("/task_plan_execution/{plan}"),
        None,
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{read}");
    assert!(tag.is_some());
    let head = tree["work_plan_execution"]["history_head"]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, segment) = case.get(&format!("{path}/history?segment={head}")).await;
    assert_eq!(StatusCode::OK, status, "{segment}");
    let events = segment.as_array().unwrap().len();
    assert!(events > 0, "{segment}");
    let (status, window) = case
        .get(&format!("{path}/history?from_sequence=2&to_sequence=3"))
        .await;
    assert_eq!(StatusCode::OK, status, "{window}");
    assert_eq!(
        vec![2, 3],
        window
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["sequence"].as_i64().unwrap())
            .collect::<Vec<_>>()
    );
    let (status, within) = case.get(&format!("{path}/history?segment={head}")).await;
    assert_eq!(
        (StatusCode::OK, events),
        (status, within.as_array().unwrap().len()),
        "{within}"
    );
}
