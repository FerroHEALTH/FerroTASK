// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's SMART App Launch 2.2.0 sign-in, against a `wiremock`
//! authorization server that is no FerroSMART: the standalone launch, the
//! EHR launch from FerroTASK's own address, the launches it refuses before
//! any authorization request, the configurations it refuses, and the
//! launch context it never keeps.

use std::collections::BTreeMap;

use axum::body::Body;
use ferrotask_console::config::Config;
use ferrotask_console::config::error::Error;
use http::{Request, StatusCode};
use serde::Serialize;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::{Console, FIRST_TOKEN, header};

/// The opaque launch value an EHR sends.
const LAUNCH: &str = "synthetic-launch-1";

/// A launch context a token answer may carry, every value invented.
const CONTEXT: &str = r#","patient":"synthetic-patient-1","encounter":"synthetic-encounter-1","ehrId":"synthetic-ehr-1","fhirContext":[{"reference":"ImagingStudy/synthetic-study-1"}]"#;

/// The SMART configuration of a FHIR server (SMART App Launch 2.2.0,
/// Conformance), the members the console reads.
#[derive(Serialize)]
struct SmartConfiguration {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
}

/// Serves at `base` a SMART configuration naming the authorization server
/// at `server`.
async fn smart_configuration(base: &MockServer, server: &str) {
    let document = SmartConfiguration {
        issuer: server.to_owned(),
        authorization_endpoint: format!("{server}/authorize"),
        token_endpoint: format!("{server}/token"),
        jwks_uri: format!("{server}/jwks"),
    };
    Mock::given(method("GET"))
        .and(path("/.well-known/smart-configuration"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(serde_json::to_string(&document).expect("a document")),
        )
        .mount(base)
        .await;
}

/// The scopes of an authorization request's `scope`.
fn scopes(query: &BTreeMap<String, String>) -> Vec<String> {
    query
        .get("scope")
        .expect("the request names its scope")
        .split(' ')
        .map(str::to_owned)
        .collect()
}

/// Asserts `scopes` asks for no patient context.
fn asks_no_patient_context(scopes: &[String]) {
    assert!(
        !scopes
            .iter()
            .any(|scope| scope.starts_with("launch/") || scope.starts_with("patient/")),
        "a context or patient scope is asked for: {scopes:?}"
    );
}

/// The `aud` the console names: FerroTASK's address, as a URL.
fn audience(console: &Console) -> String {
    url::Url::parse(&console.ferrotask.uri())
        .expect("a URL")
        .to_string()
}

/// Opens `target` with no session and answers its status, `Location` and
/// body.
async fn open(console: &Console, target: &str) -> (StatusCode, String, String) {
    let (response, body) = console
        .send(
            Request::get(target)
                .body(Body::empty())
                .expect("the test step succeeds"),
        )
        .await;
    (
        response.status(),
        header(&response, "location").to_owned(),
        body,
    )
}

// NOTE: SMART App Launch 2.2.0, App Launch, Launch App: Standalone Launch and Obtain
// authorization code: the request names the resource server as `aud`.
#[tokio::test]
async fn the_standalone_launch_signs_in_with_ferrotask_as_aud_and_no_patient_context() {
    let console = Console::start().await;
    let (cookie, query) = console
        .sign_in_through("/login", "Operator One", FIRST_TOKEN, CONTEXT)
        .await;
    assert_eq!(Some(&audience(&console)), query.get("aud"));
    assert_eq!(None, query.get("launch"), "no launch value");
    let asked = scopes(&query);
    assert!(!asked.iter().any(|scope| scope == "launch"), "{asked:?}");
    asks_no_patient_context(&asked);
    assert!(
        !console.keeps_context(&cookie),
        "the session keeps no launch context"
    );
    let (page, _) = console.get("/sign-in", &cookie).await;
    assert_ne!(
        StatusCode::UNAUTHORIZED,
        page.status(),
        "the session is live"
    );
}

// NOTE: SMART App Launch 2.2.0, App Launch, Launch App: EHR Launch: the request carries the
// `launch` scope, the EHR's `launch` value and `aud` equal to `iss`.
#[tokio::test]
async fn the_ehr_launch_from_ferrotask_signs_in_with_no_patient_context() {
    let console = Console::start().await;
    smart_configuration(&console.ferrotask, &console.issuer()).await;
    let iss = console.ferrotask.uri();
    let start = format!("/launch?iss={iss}&launch={LAUNCH}");
    let (cookie, query) = console
        .sign_in_through(&start, "Operator One", FIRST_TOKEN, CONTEXT)
        .await;
    assert_eq!(Some(&audience(&console)), query.get("aud"), "aud is iss");
    assert_eq!(Some(LAUNCH), query.get("launch").map(String::as_str));
    let asked = scopes(&query);
    assert!(asked.iter().any(|scope| scope == "launch"), "{asked:?}");
    asks_no_patient_context(&asked);
    assert!(
        !console.keeps_context(&cookie),
        "the session keeps no context member the token answer carries"
    );
}

// NOTE: SMART App Launch 2.2.0, App Launch, Launch App: EHR Launch: `iss` and `launch` are
// both required.
#[tokio::test]
async fn an_ehr_launch_without_iss_or_launch_is_refused() {
    let console = Console::start().await;
    let iss = console.ferrotask.uri();
    for target in [
        format!("/launch?launch={LAUNCH}"),
        format!("/launch?iss={iss}"),
        format!("/launch?iss=&launch={LAUNCH}"),
        String::from("/launch"),
    ] {
        let (status, location, body) = open(&console, &target).await;
        assert_eq!(StatusCode::BAD_REQUEST, status, "{target}");
        assert!(location.is_empty(), "{target} redirects to {location}");
        assert!(body.contains("no launch value"), "{target}: {body}");
    }
}

// NOTE: docs/architecture.md section 12: the console takes an EHR launch only from FerroTASK's
// `[auth] public_url`, and refuses any other `iss` before the authorization request.
#[tokio::test]
async fn an_ehr_launch_from_another_iss_is_refused_before_the_authorization_request() {
    let console = Console::start().await;
    let elsewhere = MockServer::start().await;
    smart_configuration(&elsewhere, &console.issuer()).await;
    for iss in [
        elsewhere.uri(),
        format!("{}/fhir", console.ferrotask.uri()),
        String::from("https://ehr.example.org/fhir"),
    ] {
        let target = format!("/launch?iss={iss}&launch={LAUNCH}");
        let (status, location, body) = open(&console, &target).await;
        assert_eq!(StatusCode::FORBIDDEN, status, "{iss}");
        assert!(location.is_empty(), "{iss} redirects to {location}");
        assert!(body.contains("does not take a launch"), "{iss}: {body}");
    }
    let asked = elsewhere.received_requests().await.unwrap_or_default();
    assert!(asked.is_empty(), "an untrusted iss is never read");
}

// NOTE: SMART App Launch 2.2.0, App Launch, Register App with EHR: the console holds one client
// registration, so an `iss` whose SMART configuration names another server is refused.
#[tokio::test]
async fn an_ehr_launch_whose_iss_names_another_authorization_server_is_refused() {
    let console = Console::start().await;
    smart_configuration(&console.ferrotask, "http://127.0.0.1:9").await;
    let iss = console.ferrotask.uri();
    let (status, location, _) = open(&console, &format!("/launch?iss={iss}&launch={LAUNCH}")).await;
    assert_eq!(StatusCode::FORBIDDEN, status);
    assert!(location.is_empty(), "redirects to {location}");
}

/// Resolves a console configuration whose `[oidc]` adds `extra` and whose
/// `[oidc.launch]` is `launch`.
fn resolved(extra: &str, launch: &str) -> Result<(), Error> {
    let text = format!(
        "[session]\nsecure_cookie = false\n\n\
         [oidc]\nissuer = \"https://idp.example.org\"\n\
         authorization_endpoint = \"https://idp.example.org/authorize\"\n\
         token_endpoint = \"https://idp.example.org/token\"\n\
         jwks_uri = \"https://idp.example.org/jwks\"\n\
         client_id = \"ferrotask-console\"\n\
         redirect_uri = \"http://127.0.0.1:3000/auth/callback\"\n{extra}\n\
         [oidc.launch]\n{launch}"
    );
    Config::from_sources(Some(&text), &BTreeMap::new())
        .expect("the configuration reads")
        .resolve()
        .map(|_| ())
}

/// The key a refusal names.
fn refused_key(refused: Error) -> String {
    match refused {
        Error::Missing { key } | Error::Fixed { key, .. } | Error::Scope { key, .. } => key,
        other => panic!("another refusal: {other}"),
    }
}

/// The `[oidc.launch]` of the configuration tests.
const AUDIENCE: &str = "audience = \"https://ferrotask.example.org\"\n";

#[test]
fn a_console_with_the_launch_audience_resolves() {
    resolved("", AUDIENCE).expect("the configuration resolves");
}

// NOTE: SMART App Launch 2.2.0, App Launch, Obtain authorization code: `aud` is required, so a
// console with no launch audience has no sign-in to offer.
#[test]
fn a_console_without_the_launch_audience_is_refused() {
    assert_eq!(
        "oidc.launch.audience",
        refused_key(resolved("", "").expect_err("no audience"))
    );
    assert_eq!(
        "oidc.launch.audience",
        refused_key(resolved("", "audience = \" \"\n").expect_err("an empty audience"))
    );
}

#[test]
fn a_launch_context_scope_is_refused() {
    let launch = format!("{AUDIENCE}context_scopes = [\"launch/patient\"]\n");
    assert_eq!(
        "oidc.launch.context_scopes",
        refused_key(resolved("", &launch).expect_err("a context scope"))
    );
}

#[test]
fn a_written_trusted_issuer_is_refused() {
    let launch = format!("{AUDIENCE}trusted_issuers = [\"https://ferrotask.example.org\"]\n");
    assert_eq!(
        "oidc.launch.trusted_issuers",
        refused_key(resolved("", &launch).expect_err("a trusted issuer"))
    );
}

// NOTE: SMART App Launch 2.2.0, Scopes and Launch Context: `launch`, `launch/<type>` and
// `patient/` scopes ask for patient context, which the console never holds.
#[test]
fn a_patient_or_launch_scope_is_refused() {
    for scope in [
        "patient/*.rs",
        "patient/Observation.r",
        "launch",
        "launch/encounter",
    ] {
        let extra = format!("scopes = [\"openid\", \"{scope}\"]\n");
        assert_eq!(
            "oidc.scopes",
            refused_key(resolved(&extra, AUDIENCE).expect_err("a patient scope")),
            "{scope}"
        );
    }
}
