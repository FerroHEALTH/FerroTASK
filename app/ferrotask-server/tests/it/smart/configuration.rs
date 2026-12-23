// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `/.well-known/smart-configuration`, which an app reads before a launch.
//!
//! SMART App Launch 2.2.0, Conformance, §Using Well-Known and §Metadata: the authorization server's endpoints
//! from its own metadata, `FerroTASK`'s scope capabilities, and no token
//! asked for.

#![expect(
    clippy::disallowed_types,
    reason = "the discovery document and the OpenAPI document are read as JSON, the seams they are published at"
)]

use std::collections::BTreeMap;

use ferrohealth_smart::client::assertion::jwk_set;
use ferrotask_server::config::Config;
use ferrotask_server::smart::Smart;
use ferrotask_server::smart::configuration::UNREAD;
use http::StatusCode;
use http::header::{ACCEPT, CONTENT_TYPE};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{PUBLIC, ml_dsa};

/// Where the document stands below the public base URL.
const DOCUMENT: &str = "/.well-known/smart-configuration";

/// The resource server trusting `issuer`, with `extra` TOML under `[auth]`.
fn trusting(issuer: &str, extra: &str) -> Smart {
    let text = format!(
        "[auth]\npublic_url = \"{PUBLIC}\"\n{extra}\n[auth.issuer.main]\nissuer = \"{issuer}\"\n"
    );
    let config = Config::from_sources(Some(&text), &BTreeMap::new()).unwrap();
    Smart::new(&config.auth.resolve().unwrap()).unwrap()
}

/// Serves the document of `smart` and answers its address.
async fn served(smart: &Smart) -> String {
    let router = smart.discovery().expect("a document").clone().routes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{address}{DOCUMENT}")
}

/// An authorization server publishing its metadata and an ML-DSA-65 key.
async fn authorization_server() -> MockServer {
    let server = MockServer::start().await;
    let issuer = server.uri();
    let metadata = json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/jwks"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["private_key_jwt"],
        "code_challenge_methods_supported": ["S256"],
        "scopes_supported": ["openid", "launch"],
    });
    for (at, body) in [
        ("/.well-known/oauth-authorization-server", metadata),
        (
            "/jwks",
            serde_json::from_str(&jwk_set(&[&ml_dsa("pq-1")]).to_string()).unwrap(),
        ),
    ] {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    server
}

#[tokio::test]
async fn the_document_names_the_trusted_servers_endpoints_and_ferrotasks_scopes() {
    let trusted = authorization_server().await;
    let issuer = trusted.uri();
    let at = served(&trusting(&issuer, "")).await;
    // "Responses … SHALL be JSON, regardless of `Accept` headers" (§Using Well-Known).
    let response = reqwest::Client::new()
        .get(at)
        .header(ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(StatusCode::OK, response.status());
    assert_eq!("application/json", response.headers()[CONTENT_TYPE]);
    let document: Value = response.json().await.unwrap();
    assert_eq!(
        format!("{issuer}/authorize"),
        document["authorization_endpoint"]
    );
    assert_eq!(format!("{issuer}/token"), document["token_endpoint"]);
    assert_eq!(
        json!(["authorization_code"]),
        document["grant_types_supported"]
    );
    assert_eq!(
        json!(["S256"]),
        document["code_challenge_methods_supported"]
    );
    let capabilities: Vec<&str> = document["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for own in ["openehr-proc-permission-v1", "openehr-cds-permission-v1"] {
        assert!(capabilities.contains(&own), "{own}: {capabilities:?}");
    }
    assert!(
        !capabilities.contains(&"launch-ehr"),
        "a launch mode FerroTASK does not know its EHR has is not claimed"
    );
    assert!(
        !document.to_string().contains(PUBLIC),
        "FerroTASK names no endpoint of its own: {document}"
    );
}

#[tokio::test]
async fn what_the_section_lists_is_advertised() {
    let trusted = authorization_server().await;
    let extra = "capabilities = [\"launch-ehr\"]\nscopes_supported = [\"user/plan-*.rs\"]\n";
    let at = served(&trusting(&trusted.uri(), extra)).await;
    let document: Value = reqwest::get(at).await.unwrap().json().await.unwrap();
    assert!(
        document["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("launch-ehr"))
    );
    assert_eq!(json!(["user/plan-*.rs"]), document["scopes_supported"]);
}

#[tokio::test]
async fn an_authorization_server_that_cannot_be_read_answers_503() {
    let trusted = MockServer::start().await;
    let at = served(&trusting(&trusted.uri(), "")).await;
    let response = reqwest::get(at).await.unwrap();
    assert_eq!(StatusCode::SERVICE_UNAVAILABLE, response.status());
    assert_eq!("application/problem+json", response.headers()[CONTENT_TYPE]);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(UNREAD, problem["detail"]);
    assert_eq!("P-UNAVAILABLE", problem["codes"][0]["code"]);
}

#[test]
fn the_openapi_document_describes_the_one_route() {
    let described: Value =
        serde_json::from_str(include_str!("../../../openapi-discovery.json")).unwrap();
    assert_eq!("/", described["servers"][0]["url"]);
    let paths: Vec<&String> = described["paths"].as_object().unwrap().keys().collect();
    assert_eq!(vec![DOCUMENT], paths);
    assert_eq!(json!([]), described["paths"][DOCUMENT]["get"]["security"]);
}
