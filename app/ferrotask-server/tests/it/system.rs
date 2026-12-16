// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `OPTIONS` on the base: the ITS-REST 1.1.0 System API's `Options`, held
//! to the route table and to the conformance pass lists, and served with
//! no token.

#![expect(
    clippy::disallowed_types,
    reason = "the OpenAPI document and the manifest are read as JSON, the seams they are published at"
)]

use std::collections::BTreeSet;

use axum::Router;
use axum::routing::{get, options};
use ferrotask_server::api::BASE;
use ferrotask_server::api::system::{CONFORMANCE_PROFILE, manifest, options as answer};
use http::StatusCode;
use serde_json::Value;

use crate::smart::{guarded, ml_dsa};

/// The repository root.
fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

// NOTE: ITS-REST 1.1.0 System API, "Options": the manifest carries the solution, its version, the vendor, the REST API release and the endpoints, with no member added.
#[test]
fn the_manifest_names_ferrotask_its_running_version_and_its_rest_1_1_0() {
    let manifest = serde_json::to_value(manifest()).unwrap();
    assert_eq!(
        vec![
            "conformance_profile",
            "endpoints",
            "restapi_specs_version",
            "solution",
            "solution_version",
            "vendor"
        ],
        manifest
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>()
    );
    assert_eq!("FerroTASK", manifest["solution"]);
    assert_eq!(env!("CARGO_PKG_VERSION"), manifest["solution_version"]);
    assert_eq!("Cadasto B.V.", manifest["vendor"]);
    assert_eq!("1.1.0", manifest["restapi_specs_version"]);
}

#[test]
fn the_endpoints_are_the_top_level_resources_of_the_route_table() {
    let document: Value = serde_json::from_str(include_str!("../../openapi.json")).unwrap();
    let described: BTreeSet<String> = document["paths"]
        .as_object()
        .unwrap()
        .keys()
        .filter_map(|path| {
            let first = path.trim_start_matches('/').split('/').next()?;
            (!first.is_empty()).then(|| format!("/{first}"))
        })
        .collect();
    let listed: BTreeSet<String> = manifest().endpoints.into_iter().collect();
    assert_eq!(described, listed);
    assert_eq!(listed.len(), manifest().endpoints.len(), "each once");
}

/// The classes of `draft` that `CONFORMANCE_PROFILE` claims.
fn claimed(draft: &str) -> BTreeSet<String> {
    CONFORMANCE_PROFILE
        .split("; ")
        .find_map(|part| part.strip_prefix(draft)?.strip_prefix(": "))
        .unwrap_or_else(|| panic!("the profile names {draft}"))
        .split(' ')
        .map(str::to_owned)
        .collect()
}

/// The case directory of each case on the pass list of `corpus`.
fn passed(corpus: &str) -> BTreeSet<String> {
    let list = std::fs::read_to_string(
        root()
            .join("conformance")
            .join(corpus)
            .join("pass-list.txt"),
    )
    .unwrap();
    list.lines()
        .filter_map(|line| line.strip_prefix("cases/"))
        .map(|case| case.split('/').next().unwrap().to_owned())
        .collect()
}

// NOTE: PROC 2.0.0 draft, "Conformance classes" and its rule tables: D rules show D and L, history rules E and S, worklist rules W, service rules S.
#[test]
fn the_proc_classes_claimed_are_those_its_passing_cases_show_and_the_rest_binding() {
    let mut shown = BTreeSet::new();
    for rule in passed("tp-cases") {
        let classes: &[&str] = match rule.chars().next() {
            Some('D') => &["D", "L"],
            Some('L') => &["L"],
            Some('E') => &["E"],
            Some('H') => &["E", "S"],
            Some('W') => &["W"],
            Some('S') => &["S"],
            _ => panic!("the pass list names the rule {rule} of no class"),
        };
        shown.extend(classes.iter().map(|class| (*class).to_owned()));
    }
    // NOTE: no specification governs this: our own design; R is shown by this crate's REST cases (api_e2e, openapi), which the TP corpus does not hold.
    assert!(
        root()
            .join("app/ferrotask-server/tests/it/api_e2e/mod.rs")
            .exists()
    );
    shown.insert(String::from("R"));
    assert_eq!(claimed("openehr_proc 2.0.0-draft"), shown);
}

// NOTE: CDS 3.0.0 draft, master13 "Conformance classes": load, request and evaluation cases show Core, the retrieve service Data, the automation cases Automation.
#[test]
fn the_cds_classes_claimed_are_those_its_passing_cases_show_and_the_bindings() {
    let mut shown = BTreeSet::new();
    for suite in passed("cds-cases") {
        let class = match suite.as_str() {
            "invalid" | "valid" | "request" => "Core",
            "service" => "Data",
            "automation" => "Automation",
            _ => panic!("the pass list names the suite {suite} of no class"),
        };
        shown.insert(class.to_owned());
    }
    // NOTE: no specification governs this: our own design; CDS-Hooks and REST are shown by this crate's hooks and REST cases, which the CDS corpus does not hold.
    for (class, witness) in [
        (
            "CDS-Hooks",
            "app/ferrotask-server/tests/it/hooks_e2e/mod.rs",
        ),
        ("REST", "app/ferrotask-server/tests/it/api_e2e/mod.rs"),
    ] {
        assert!(root().join(witness).exists(), "{class} by {witness}");
        shown.insert(class.to_owned());
    }
    assert_eq!(claimed("openehr_cds 3.0.0-draft"), shown);
}

// NOTE: ITS-REST 1.1.0 System API, "Options": the route declares `security: []`, so it answers without a token.
#[tokio::test]
async fn options_on_the_base_answers_the_manifest_without_a_token() {
    let key = ml_dsa("options-key");
    let routes = Router::new().nest(
        BASE,
        Router::new()
            .route("/", options(answer))
            .route("/work_plan_execution", get(answer)),
    );
    let (app, _claims, _keys) = guarded(routes, &[&key], "", "");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();
    let response = client
        .request(reqwest::Method::OPTIONS, format!("http://{address}{BASE}"))
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::OK, response.status());
    assert_eq!("OPTIONS", response.headers()["allow"]);
    let body: Value = response.json().await.unwrap();
    assert_eq!(serde_json::to_value(manifest()).unwrap(), body);
    let refused = client
        .get(format!("http://{address}{BASE}/work_plan_execution"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        StatusCode::UNAUTHORIZED,
        refused.status(),
        "no other route opens without a token"
    );
}
