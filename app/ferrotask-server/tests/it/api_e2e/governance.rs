// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The settings and halts governed through the API.

use super::*;

use reqwest::StatusCode;
use serde_json::json;

#[tokio::test]
async fn the_settings_and_halts_are_governed_through_the_api() {
    const CASE: &str = "the_settings_and_halts_are_governed_through_the_api";
    if !admitted(CASE) {
        return;
    }
    Box::pin(governed()).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "the journey checks each step where it happens"
)]
async fn governed() {
    use reqwest::Method;
    let case = Box::pin(case()).await;
    let (admin, second) = (case.admin.clone(), case.second.clone());
    let none = (None, None);

    let (status, _, groups) = send(&case, &admin, (Method::GET, "/setting"), none, None).await;
    assert_eq!(StatusCode::OK, status, "{groups}");
    assert_ne!(Some(0), groups.as_array().map(Vec::len));
    let (status, tag, limits) =
        send(&case, &admin, (Method::GET, "/setting/limits"), none, None).await;
    assert_eq!(StatusCode::OK, status, "{limits}");
    let tag = tag.unwrap();
    let mut value = limits["value"].clone();
    value["per_api_client"] = json!(value["per_api_client"].as_u64().unwrap() + 1);
    let value = json!({"group": "limits", "value": value});
    let change = (Method::POST, "/change_request");
    let (status, _, missing) = send(&case, &admin, change.clone(), none, Some(&value)).await;
    assert_eq!(StatusCode::BAD_REQUEST, status);
    assert_eq!("P-IF-MATCH", code(&missing));
    let (status, _, _) = send(
        &case,
        &admin,
        change.clone(),
        (Some("\"limits::0\""), None),
        Some(&value),
    )
    .await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status);
    let (status, new_tag, at_once) =
        send(&case, &admin, change, (Some(&tag), None), Some(&value)).await;
    assert_eq!(
        StatusCode::OK,
        status,
        "an operational change applies at once: {at_once}"
    );
    assert_ne!(Some(tag), new_tag);

    let (_, roles_tag, roles) =
        send(&case, &admin, (Method::GET, "/setting/roles"), none, None).await;
    let mut widened = roles["value"].clone();
    widened["operator"] = json!("ops");
    let mut widened = json!({"group": "roles", "value": widened});
    let propose = (Method::POST, "/change_request");
    let (status, request_tag, proposed) = send(
        &case,
        &admin,
        propose.clone(),
        (roles_tag.as_deref(), None),
        Some(&widened),
    )
    .await;
    assert_eq!(
        StatusCode::CREATED,
        status,
        "a security change waits: {proposed}"
    );
    let id = proposed["uid"].as_i64().unwrap();
    let request_tag = request_tag.unwrap();
    let (status, _, open) = send(&case, &admin, (Method::GET, "/change_request"), none, None).await;
    assert_eq!(StatusCode::OK, status);
    assert!(open.as_array().unwrap().iter().any(|row| row["uid"] == id));
    let path = format!("/change_request/{id}/decision");
    let approve = json!({"state": "approved"});
    let (status, _, own) = send(
        &case,
        &admin,
        (Method::POST, &path),
        (Some(&request_tag), None),
        Some(&approve),
    )
    .await;
    assert_eq!(
        StatusCode::FORBIDDEN,
        status,
        "a proposer never approves: {own}"
    );
    let (status, _, _) = send(&case, &second, (Method::POST, &path), none, Some(&approve)).await;
    assert_eq!(StatusCode::BAD_REQUEST, status);
    let (status, _, decided) = send(
        &case,
        &second,
        (Method::POST, &path),
        (Some(&request_tag), None),
        Some(&approve),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{decided}");
    assert_eq!("approved", decided["state"]);
    let (status, _, _) = send(
        &case,
        &admin,
        (Method::GET, &format!("/change_request/{id}")),
        none,
        None,
    )
    .await;
    assert_eq!(StatusCode::NOT_FOUND, status);
    let (_, roles_tag, _) = send(&case, &admin, (Method::GET, "/setting/roles"), none, None).await;
    widened["value"]["operator"] = json!("ops-2");
    let (status, withdraw_tag, again) = send(
        &case,
        &admin,
        propose,
        (roles_tag.as_deref(), None),
        Some(&widened),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{again}");
    let withdraw = format!("/change_request/{}", again["uid"]);
    let (status, _, _) = send(
        &case,
        &admin,
        (Method::DELETE, &withdraw),
        (withdraw_tag.as_deref(), None),
        None,
    )
    .await;
    assert_eq!(StatusCode::NO_CONTENT, status);

    let (status, _, safe) = send(&case, &admin, (Method::GET, "/halt/safe_mode"), none, None).await;
    assert_eq!(
        StatusCode::NOT_FOUND,
        status,
        "the store is not in safe mode: {safe}"
    );
    let (status, _, _) = send(
        &case,
        &admin,
        (Method::DELETE, "/halt/safe_mode"),
        (Some("\"safe_mode::on\""), None),
        None,
    )
    .await;
    assert_eq!(
        StatusCode::NOT_FOUND,
        status,
        "the store is not in safe mode"
    );
    let halt = json!({"reason": "recall of lot 7"});
    let (status, halt_tag, set) =
        send(&case, &admin, (Method::POST, "/halt"), none, Some(&halt)).await;
    assert_eq!(StatusCode::CREATED, status, "{set}");
    let (status, _, halts) = send(&case, &admin, (Method::GET, "/halt"), none, None).await;
    assert_eq!(
        (StatusCode::OK, true),
        (status, halts["global"].as_bool().unwrap())
    );
    let release = (Method::DELETE, "/halt/global");
    let (status, _, _) = send(
        &case,
        &admin,
        release.clone(),
        (halt_tag.as_deref(), None),
        None,
    )
    .await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "a release records its reason"
    );
    let (status, _, _) = send(
        &case,
        &admin,
        release,
        (
            halt_tag.as_deref(),
            Some("description.value=\"lot 7 cleared\""),
        ),
        None,
    )
    .await;
    assert_eq!(StatusCode::NO_CONTENT, status);
    let (status, _, _) = send(&case, &admin, (Method::GET, "/halt/global"), none, None).await;
    assert_eq!(StatusCode::NOT_FOUND, status);
    let (status, _, halts) = send(&case, &admin, (Method::GET, "/halt"), none, None).await;
    assert_eq!(
        (StatusCode::OK, Some(0)),
        (status, halts["held_commits"].as_array().map(Vec::len))
    );
    let unknown = format!("/held_commit/{}/decision", uuid::Uuid::nil());
    let (status, _, _) = send(
        &case,
        &admin,
        (Method::POST, &unknown),
        none,
        Some(&json!({"outcome": "release", "reason": "checked"})),
    )
    .await;
    assert_eq!(StatusCode::NOT_FOUND, status);
}
