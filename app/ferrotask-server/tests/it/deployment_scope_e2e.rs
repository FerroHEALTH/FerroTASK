// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Each deployment route authorises by the kind of definition deployed, a
//! work plan's under the `plan-` scope and a decision module's under the
//! `module-` scope, and a module's deployment answers the CDS binding's
//! codes (the FerroHEALTH governance profile, "Routes and codes"). The case
//! says it skipped and returns at once without `FERROTASK_E2E=1`.

#![expect(clippy::disallowed_types, reason = "the binding's bodies are JSON")]

use ferrotask_cds::trust::Keyring;
use ferrotask_server::settings::rights::{Person, Role};
use reqwest::{Method, StatusCode};
use serde_json::Value;

use crate::api_e2e::{
    Case, api_as, approve, case, code, deploy, send, serve_api, serve_as, work_plan,
};
use crate::cds_binding_e2e::served;
use crate::commit_e2e::adapter;
use crate::hooks_module::{signed, uploaded};
use crate::settings_e2e::{admitted, deviates_on_ehrbase};
use crate::withdraw_e2e::body as module_body;
use ferrotask_testkit::module::MODULE_ID;

// NOTE: FerroHEALTH governance profile, "Routes and codes": the module- scope's u covers deployment and its d withdrawal, so a plan- scope reaches no module's deployment.
#[tokio::test]
async fn each_deployment_route_refuses_a_token_of_the_other_family() {
    const CASE: &str = "each_deployment_route_refuses_a_token_of_the_other_family";
    if !admitted(CASE) {
        return;
    }
    // NOTE: EHRbase's EHR answer has no ehr_access (#657), and its stored query name carries the version (#655).
    deviates_on_ehrbase(&[655, 657], CASE, Box::pin(scoped())).await;
}

async fn scoped() {
    let case = Box::pin(case()).await;
    let (status, loaded) = case
        .post("/definition", &work_plan("1.0.0", "Scope note"))
        .await;
    assert_eq!(StatusCode::CREATED, status, "{loaded}");
    approve(&case.stores, loaded["content_hash"].as_str().unwrap()).await;
    let plan = case.deployed("1.0.0").await;
    let served = served(&case).await;
    let module = signed(&served, |_| {});
    uploaded(
        &case.stores,
        (&module.text, MODULE_ID),
        &module.keyring,
        &served,
    )
    .await;
    let (officer, _officer_server) = serve_as(
        &case.stores,
        case.service.clone(),
        (adapter(&case.cdr), module.keyring.clone()),
        &case.log,
        Person::new("privacy-1", [Role::PrivacyOfficer]),
        Vec::new(),
    )
    .await;
    let (status, _, deployed) = send(
        &case,
        &officer,
        (Method::POST, "/deployment"),
        (None, None),
        Some(&module_body()),
    )
    .await;
    assert_eq!(StatusCode::CREATED, status, "{deployed}");
    module_codes(&case, &officer, &deployed).await;

    let (plan_only, _plan_server) =
        narrow(&case, module.keyring.clone(), "user/plan-*.cruds").await;
    let (module_only, _module_server) =
        narrow(&case, module.keyring.clone(), "user/module-*.cruds").await;
    refused_on_every_route(
        &case,
        &plan_only,
        (&deployed, &module_body()),
        "B-FORBIDDEN",
    )
    .await;
    refused_on_every_route(
        &case,
        &module_only,
        (&plan, &deploy("1.0.0")),
        "P-FORBIDDEN",
    )
    .await;
    for (base, own) in [(&module_only, &deployed), (&plan_only, &plan)] {
        let path = format!("/deployment/{}", own["uid"].as_str().unwrap());
        let (status, _, read) = send(&case, base, (Method::GET, &path), (None, None), None).await;
        assert_eq!(
            StatusCode::OK,
            status,
            "its own family's scope reads it: {read}"
        );
    }
}

/// The base URL and server of the API for a caller holding only `scope`.
async fn narrow(case: &Case, trust: Keyring, scope: &str) -> (String, tokio::task::JoinHandle<()>) {
    let api = api_as(
        &case.stores,
        case.service.clone(),
        (adapter(&case.cdr), trust),
        &case.log,
        (Person::new("nurse-narrow", []), Vec::new()),
        scope,
    )
    .await;
    serve_api(api).await
}

/// Whether each deployment route, for the deployment `deployed` with the
/// body `body`, refuses the caller at `base` with `refusal`.
async fn refused_on_every_route(
    case: &Case,
    base: &str,
    (deployed, body): (&Value, &Value),
    refusal: &str,
) {
    let id = deployed["uid"].as_str().unwrap();
    let version = &deployed["version"];
    let tag = format!("\"{id}::{version}\"");
    let path = format!("/deployment/{id}");
    for (method, route, tag, body) in [
        (Method::POST, String::from("/deployment"), None, Some(body)),
        (Method::GET, path.clone(), None, None),
        (Method::PUT, path.clone(), Some(tag.as_str()), Some(body)),
        (
            Method::DELETE,
            format!("{path}::ferrotask::{version}"),
            Some(tag.as_str()),
            None,
        ),
        (Method::GET, format!("{path}/history"), None, None),
    ] {
        let (status, _, refused) =
            send(case, base, (method.clone(), &route), (tag, None), body).await;
        assert_eq!(StatusCode::FORBIDDEN, status, "{method} {route}: {refused}");
        assert_eq!(refusal, code(&refused), "{method} {route}: {refused}");
    }
}

/// Whether a redeployment of the module's deployment `deployed` without
/// `If-Match` and under a stale tag answers the CDS binding's codes.
async fn module_codes(case: &Case, officer: &str, deployed: &Value) {
    let id = deployed["uid"].as_str().unwrap();
    let path = format!("/deployment/{id}");
    let put = (Method::PUT, path.as_str());
    let body = module_body();
    let (status, _, refused) = send(case, officer, put.clone(), (None, None), Some(&body)).await;
    assert_eq!(StatusCode::BAD_REQUEST, status, "{refused}");
    assert_eq!("B-IF-MATCH", code(&refused), "{refused}");
    let stale = format!("\"{id}::9\"");
    let (status, _, refused) = send(case, officer, put, (Some(&stale), None), Some(&body)).await;
    assert_eq!(StatusCode::PRECONDITION_FAILED, status, "{refused}");
    assert_eq!("B-STALE", code(&refused), "{refused}");
    let (status, _, history) = send(
        case,
        officer,
        (Method::GET, &format!("{path}/history")),
        (None, None),
        None,
    )
    .await;
    assert_eq!(StatusCode::OK, status, "{history}");
}
