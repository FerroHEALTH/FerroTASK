// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The withdrawal of a decision module's deployment through `DELETE
//! /deployment/{version_uid}` (the FerroHEALTH governance profile,
//! "Deployments" and "Routes and codes"; ITS-REST 1.1.0 EHR API, "Delete
//! COMPOSITION"). The case says it skipped and returns at once without
//! `FERROTASK_E2E=1`.

#![expect(clippy::disallowed_types, reason = "the binding's bodies are JSON")]

use ferrotask_operator_api::settings::rights::Role;
use ferrotask_server::settings::rights::Person;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::api_e2e::{Case, case, code, send, serve_as};
use crate::cds_binding_e2e::{request, served};
use crate::hooks_module::{signed, uploaded};
use crate::reference_cdr_e2e::adapter;
use crate::settings_e2e::{admitted, deviates_on_ehrbase};
use ferrotask_testkit::module::MODULE_ID;

// NOTE: FerroHEALTH governance profile, "Deployments": a DELETE of the latest version_uid withdraws the deployment, which then serves nothing.
#[tokio::test]
async fn a_module_deployment_is_withdrawn_at_its_latest_version_and_serves_nothing() {
    const CASE: &str = "a_module_deployment_is_withdrawn_at_its_latest_version_and_serves_nothing";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], CASE, Box::pin(withdrawn())).await;
}

/// A `DEPLOYMENT` of the end-to-end note module.
pub(crate) fn module_body() -> Value {
    json!({
        "_type": "DEPLOYMENT",
        "definition": MODULE_ID,
        "data_category": {"terminology_id": "local", "code_string": "notes"},
        "triggers": [{"_type": "TRIGGER_BINDING", "kind": "record_opened"}]
    })
}

/// The status and first code of a `DELETE` of `version_uid` under `tag`.
async fn delete(
    case: &Case,
    base: &str,
    version_uid: &str,
    tag: Option<&str>,
) -> (StatusCode, Option<String>, Value) {
    send(
        case,
        base,
        (Method::DELETE, &format!("/deployment/{version_uid}")),
        (tag, None),
        None,
    )
    .await
}

async fn withdrawn() {
    let case = Box::pin(case()).await;
    let served = served(&case).await;
    let module = signed(&served, |_| {});
    uploaded(
        &case.stores,
        (&module.text, MODULE_ID),
        &module.keyring,
        &served,
    )
    .await;
    let (officer, _server) = serve_as(
        &case.stores,
        case.service.clone(),
        (adapter(&case.cdr), module.keyring.clone()),
        &case.log,
        Person::new("privacy-1", [Role::PrivacyOfficer]),
        Vec::new(),
    )
    .await;
    let (status, first_tag, first) = send(
        &case,
        &officer,
        (Method::POST, "/deployment"),
        (None, None),
        Some(&module_body()),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{first}");
    let id = first["uid"].as_str().unwrap().to_owned();
    let (status, tag, second) = send(
        &case,
        &officer,
        (Method::PUT, &format!("/deployment/{id}")),
        (first_tag.as_deref(), None),
        Some(&module_body()),
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{second}");
    refused(&case, &officer, &id, (first_tag.as_deref(), tag.as_deref())).await;
    let (status, withdrawal_tag, answer) = delete(
        &case,
        &officer,
        &format!("{id}::ferrotask::2"),
        tag.as_deref(),
    )
    .await;
    assert_eq!(StatusCode::NO_CONTENT, status, "{answer}");
    assert_eq!(Some(format!("\"{id}::3\"")), withdrawal_tag);
    kept(&case, &officer, &id).await;
    ended(&case, &officer, &id, withdrawal_tag.as_deref()).await;
}

/// Whether a withdrawal of the deployment `id` at version 2 is refused
/// without `If-Match`, under the stale tag `tags.0`, at version 1 under the
/// latest tag `tags.1`, and for a path that is no `version_uid`.
async fn refused(case: &Case, officer: &str, id: &str, tags: (Option<&str>, Option<&str>)) {
    let (stale, tag) = tags;
    let (old, latest) = (format!("{id}::ferrotask::1"), format!("{id}::ferrotask::2"));
    let (status, _, refused) = delete(case, officer, &latest, None).await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{refused}");
    assert_eq!("B-IF-MATCH", code(&refused), "{refused}");
    let (status, _, refused) = delete(case, officer, &latest, stale).await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status, "{refused}");
    assert_eq!("B-STALE", code(&refused), "{refused}");
    let (status, named, refused) = delete(case, officer, &old, tag).await;
    assert_eq!(StatusCode::CONFLICT, status, "{refused}");
    assert_eq!("B-STATE", code(&refused), "{refused}");
    assert_eq!(tag, named.as_deref(), "the refusal names the latest tag");
    let (status, _, refused) = delete(case, officer, "not-a-version-uid", tag).await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{refused}");
}

/// Whether the withdrawn deployment `id` reads as deleted and keeps every
/// version in its history.
async fn kept(case: &Case, officer: &str, id: &str) {
    let path = format!("/deployment/{id}");
    let none = (None, None);
    let (status, _, read) = send(case, officer, (Method::GET, &path), none, None).await;
    assert_eq!(
        StatusCode::NO_CONTENT,
        status,
        "a withdrawn deployment reads as deleted: {read}"
    );
    let history = format!("{path}/history");
    let (status, _, history) = send(case, officer, (Method::GET, &history), none, None).await;
    assert_eq!(StatusCode::OK, status, "{history}");
    let changes: Vec<&str> = history["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            item["audits"][0]["change_type"]["defining_code"]["code_string"]
                .as_str()
                .unwrap()
        })
        .collect();
    assert_eq!(
        vec!["249", "251", "523"],
        changes,
        "the history keeps every version"
    );
}

/// Whether the withdrawn deployment `id`, whose withdrawal answered `tag`,
/// takes no withdrawal, no version and no evaluation, and is not listed.
async fn ended(case: &Case, officer: &str, id: &str, tag: Option<&str>) {
    let none = (None, None);
    let (status, _, again) = delete(case, officer, &format!("{id}::ferrotask::3"), tag).await;
    assert_eq!(
        StatusCode::BAD_REQUEST,
        status,
        "withdrawn already: {again}"
    );
    assert_eq!("B-REQUEST", code(&again), "{again}");
    let path = format!("/deployment/{id}");
    let (status, _, redeployed) = send(
        case,
        officer,
        (Method::PUT, &path),
        (tag, None),
        Some(&module_body()),
    )
    .await;
    assert_eq!(
        StatusCode::CONFLICT,
        status,
        "a withdrawn deployment takes no version: {redeployed}"
    );
    assert_eq!("B-STATE", code(&redeployed), "{redeployed}");
    let (status, _, result) = send(
        case,
        officer,
        (Method::POST, "/evaluation"),
        none,
        Some(&request(MODULE_ID, &case.ehr_id)),
    )
    .await;
    assert_eq!(
        StatusCode::UNPROCESSABLE_ENTITY,
        status,
        "no deployment serves the module: {result}"
    );
    assert_eq!("R-MODULE", code(&result), "{result}");
    let (status, _, listed) = send(case, officer, (Method::GET, "/deployment"), none, None).await;
    assert_eq!(StatusCode::OK, status, "{listed}");
    assert_eq!(json!([]), listed, "discovery lists no withdrawn deployment");
}
