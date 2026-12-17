// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A work plan deploys in the lifecycle states `create_execution` admits,
//! `published` and `release_candidate` (PROC 2.0.0 draft, "Execution
//! operations"), and a deployment or a creation of a plan in another state,
//! declared or reached by a `set_lifecycle_state` move, answers
//! `P-DEFINITION` (`docs/architecture.md` section 7.1).

use super::*;

use reqwest::{Method, StatusCode};
use serde_json::json;

#[tokio::test]
async fn a_work_plan_deploys_only_when_published_or_a_release_candidate() {
    const CASE: &str = "a_work_plan_deploys_only_when_published_or_a_release_candidate";
    if !admitted(CASE) {
        return;
    }
    deviates_on_ehrbase(&[655], CASE, Box::pin(each_state())).await;
}

/// The identifier of the API plan at `version` with the version modifier
/// `modifier`.
fn identified(version: &str, modifier: &str) -> String {
    format!("org.example.hospital::openEHR-PROC-WORK_PLAN.api_state.v{version}{modifier}")
}

/// A deployment of the definition `id`.
fn deployment_of(id: &str) -> Value {
    let mut deployment = deploy("1.0.0");
    deployment["definition"] = json!(id);
    deployment
}

/// Loads and approves `plan`, answering its identifier.
async fn loaded(case: &Case, plan: &Value) -> String {
    let (status, loaded) = case.post("/definition", plan).await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    plan["definition_id"]["value"].as_str().unwrap().to_owned()
}

/// Moves the loaded definition `id` to `state` as a clinical approver.
async fn moved(case: &Case, id: &str, state: &str) {
    let path = format!("/definition/{id}");
    let (_, tag, _) = case
        .act(None, (Method::GET, &path), (None, None), None)
        .await;
    let (status, _, answer) = case
        .act(
            Some("approver"),
            (Method::PUT, &format!("{path}/lifecycle_state")),
            (tag.as_deref(), None),
            Some(&json!({"lifecycle_state": state})),
        )
        .await;
    assert_eq!(StatusCode::OK, status, "{answer}");
}

/// Asserts that `answer` refuses a definition in a state the operation
/// does not admit.
fn assert_lifecycle_refused(what: &str, (status, refused): &(StatusCode, Value)) {
    assert_eq!(StatusCode::CONFLICT, *status, "{what}: {refused}");
    assert_eq!("P-DEFINITION", code(refused), "{what}: {refused}");
}

async fn each_state() {
    let case = Box::pin(case()).await;

    let candidate = loaded(&case, &work_plan("1.0.0", "API candidate")).await;
    let (status, deployed) = case.post("/deployment", &deployment_of(&candidate)).await;
    assert_eq!(StatusCode::CREATED, status, "release_candidate: {deployed}");

    let mut published_plan = published(&identified("2.0.0", ""), "00");
    published_plan["authentication"]["approvals"][0]["digest"] =
        published_plan["authentication"]["digest"].clone();
    let released = loaded(&case, &published_plan).await;
    let (status, deployed) = case.post("/deployment", &deployment_of(&released)).await;
    assert_eq!(StatusCode::CREATED, status, "published: {deployed}");

    let mut development = work_plan("1.0.0", "API development");
    development["definition_id"]["value"] = json!(identified("3.0.0", "-alpha.1"));
    development["description"]["lifecycle_state"] = json!("development");
    let development = loaded(&case, &development).await;
    assert_lifecycle_refused(
        "development",
        &case.post("/deployment", &deployment_of(&development)).await,
    );

    // NOTE: PROC 2.0.0 draft, "Versioning": a move to deprecated or rejected is the definition's state from then on, so its deployment takes no new version and no execution starts.
    let mut deprecated = published(&identified("4.0.0", ""), "00");
    deprecated["authentication"]["approvals"][0]["digest"] =
        deprecated["authentication"]["digest"].clone();
    let deprecated = loaded(&case, &deprecated).await;
    let mut rejected = work_plan("1.0.0", "API rejected");
    rejected["definition_id"]["value"] = json!(identified("5.0.0", "-rc.1"));
    let rejected = loaded(&case, &rejected).await;
    for (id, state) in [(&deprecated, "deprecated"), (&rejected, "rejected")] {
        let (status, tag, deployed) = send(
            &case,
            &case.base,
            (Method::POST, "/deployment"),
            (None, None),
            Some(&deployment_of(id)),
        )
        .await;
        assert_eq!(
            StatusCode::CREATED,
            status,
            "{state} before the move: {deployed}"
        );
        moved(&case, id, state).await;
        assert_lifecycle_refused(
            &format!("a new deployment of a {state} plan"),
            &case.post("/deployment", &deployment_of(id)).await,
        );
        let (status, _, refused) = send(
            &case,
            &case.base,
            (
                Method::PUT,
                &format!("/deployment/{}", deployed["uid"].as_str().unwrap()),
            ),
            (tag.as_deref(), None),
            Some(&deployment_of(id)),
        )
        .await;
        assert_lifecycle_refused(
            &format!("a new version of a {state} plan's deployment"),
            &(status, refused),
        );
        assert_lifecycle_refused(
            &format!("an execution of a {state} plan"),
            &case.create(id, json!({})).await,
        );
    }
}
