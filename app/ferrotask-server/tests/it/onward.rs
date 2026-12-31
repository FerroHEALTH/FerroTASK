// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The admission of a signed-in caller and the token exchange of their CDR
//! calls (`docs/architecture.md` sections 9.5, 11.3 and 11.5), behind the
//! SMART guard: a route that never calls the CDR never exchanges, a route
//! that does exchanges once however many calls it makes, every refusal of
//! the exchange answers with its status, and every call is recorded in the
//! person's name. The authorization server and the CDR are stubs.

#![expect(
    clippy::disallowed_types,
    reason = "the stub authorization server's tokens and answers are JSON on the wire"
)]

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ferrohealth_smart::client::assertion::AssertionKey;
use ferrohealth_smart::client::onward::Target;
use ferrohealth_smart::client::onward::exchange::Onward;
use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrohealth_smart::config::onward::OnwardLane;
use ferrohealth_smart::kind::IssuerKind;
use ferrohealth_smart::profile::{Profile, ProfileKeys};
use ferrohealth_smart::resource::Settings;
use ferrohealth_smart::scope::ScopeSet;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::onward::CdrOnward;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_server::api::error::ApiError;
use ferrotask_server::api::{Admit, onward};
use ferrotask_server::smart::honours::Honours;
use http::StatusCode;
use openehr_its::rest::client::Credentials;
use serde_json::{Value, json};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Respond, ResponseTemplate};

use crate::access::{Memory, memory};
use crate::cdr::one_try_config;
use crate::smart::{ISSUER, guarded, ml_dsa, token};

/// FerroTASK's client at the CDR's authorization server.
const CLIENT: &str = "ferrotask";

/// The CDR's audience.
const AUDIENCE: &str = "https://cdr.ferrotask.test";

/// The person every case signs in as.
const PERSON: &str = "clinician-7";

/// The REST API's base path.
const REST: &str = "/ferrotask/rest/openehr/v1";

/// The token endpoint: it issues a token for the subject token's `sub`
/// under the scope asked.
struct Exchange;

impl Respond for Exchange {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let form: Vec<(String, String)> = url::form_urlencoded::parse(&request.body)
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
        let field = |name: &str| {
            form.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .unwrap()
        };
        let subject = field("subject_token");
        let payload = subject.split('.').nth(1).unwrap();
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap();
        let now = jiff::Timestamp::now().as_second();
        let issued = json!({
            "iss": ISSUER, "sub": claims["sub"], "aud": AUDIENCE, "iat": now, "exp": now + 300,
            "jti": format!("issued-{}", claims["jti"]), "client_id": CLIENT, "scope": field("scope"),
        });
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256","typ":"JWT"}"#);
        let token = format!(
            "{header}.{}.c2ln",
            URL_SAFE_NO_PAD.encode(issued.to_string())
        );
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": token,
            "issued_token_type": "urn:ietf:params:oauth:token-type:access_token",
            "token_type": "Bearer",
            "expires_in": 300,
        }))
    }
}

/// The onward lane to the authorization server at `base`, exchanging the
/// tokens of `issuer` under the scope ceiling `ceiling`, or none.
fn lane(base: &str, issuer: &str, ceiling: Option<&'static str>) -> CdrOnward {
    let endpoint = Endpoint::Token(url::Url::parse(&format!("{base}/token")).unwrap());
    let pem = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65)
        .unwrap()
        .serialize_pem();
    let key = AssertionKey::from_pem(pem.as_bytes(), None, None).unwrap();
    let credentials = ClientCredentials::with_private_key_jwt(endpoint, CLIENT.to_owned(), key);
    let mut settings = Settings::new(ISSUER, CLIENT, IssuerKind::Smart);
    settings.profile = Profile::default().with_keys(ProfileKeys {
        max_onward_lifetime: Some(ferrohealth_config::units::Duration::from_secs(3600)),
        ..ProfileKeys::default()
    });
    let lane = OnwardLane {
        onward: Onward::new(settings, credentials).unwrap(),
        target: Target::new([AUDIENCE]).with_indicator(AUDIENCE),
    };
    CdrOnward::new(lane, issuer, move || {
        Ok(ceiling.map(|scope| ScopeSet::parse(scope).unwrap()))
    })
}

/// A route that admits its caller and never calls the CDR, as the settings
/// routes do.
async fn admitted(State(admit): State<Arc<dyn Admit>>, request: Request) -> Response {
    let (mut parts, _body) = request.into_parts();
    match admit.principal(&mut parts).await {
        Ok(_principal) => "admitted".into_response(),
        Err(refused) => refused,
    }
}

/// A route that admits its caller and asks the CDR about two EHRs, mapping
/// a failure as every route that reaches the CDR does.
async fn two_reads(State(admit): State<Arc<dyn Admit>>, request: Request) -> Response {
    let (mut parts, _body) = request.into_parts();
    let principal = match admit.principal(&mut parts).await {
        Ok(principal) => principal,
        Err(refused) => return refused,
    };
    for ehr in ["ehr-synthetic-1", "ehr-synthetic-2"] {
        if let Err(error) = principal.cdr.reads_ehr(&EhrId::new(ehr)).await {
            return ApiError::cdr(&error).into_response();
        }
    }
    "read".into_response()
}

/// One case: the stub authorization server and CDR, the access records
/// and the guarded API's base URL.
struct Case {
    server: MockServer,
    records: Arc<Memory>,
    base: String,
    key: AssertionKey,
    _keys: tempfile::TempDir,
}

impl Case {
    /// Serves the guarded routes, exchanging under `ceiling`.
    async fn start(ceiling: Option<&'static str>) -> Self {
        Self::start_for(ISSUER, ceiling).await
    }

    /// Serves the guarded routes, exchanging the tokens of `issuer` under
    /// `ceiling`.
    async fn start_for(issuer: &str, ceiling: Option<&'static str>) -> Self {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path_regex(r"^/openehr/v1/ehr/[^/]+$"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let (log, records) = memory();
        let url = url::Url::parse(&format!("{}/openehr/v1", server.uri())).unwrap();
        let located = url.clone();
        let cdr = ItsRestCdr::new(
            &one_try_config(),
            move || Some(located.clone()),
            Credentials::bearer("service-token-synthetic"),
        )
        .unwrap();
        let admit: Arc<dyn Admit> = Arc::new(onward::Onward::new(
            lane(&server.uri(), issuer, ceiling),
            cdr,
            log,
            move || Some(url.clone()),
            Honours::none(),
        ));
        let routes = Router::new()
            .route(&format!("{REST}/setting"), get(admitted))
            .route(&format!("{REST}/change_request"), post(admitted))
            .route(&format!("{REST}/work_plan_execution"), get(two_reads))
            .with_state(admit);
        let key = ml_dsa("pq-onward");
        let (app, _claims, keys) = guarded(routes, &[&key], "", "");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            server,
            records,
            base: format!("http://{address}{REST}"),
            key,
            _keys: keys,
        }
    }

    /// Mounts the token endpoint answering `response`, or issuing tokens.
    async fn exchanging(&self, response: Option<ResponseTemplate>) {
        let mock = Mock::given(method("POST")).and(path("/token"));
        match response {
            Some(response) => mock.respond_with(response).mount(&self.server).await,
            None => mock.respond_with(Exchange).mount(&self.server).await,
        }
    }

    /// Sends `method` to `route` with a token holding `scope` and `roles`,
    /// and returns the status and the problem body, if any.
    async fn send(
        &self,
        method: http::Method,
        route: &str,
        scope: &str,
        roles: &[&str],
    ) -> (StatusCode, Value) {
        let bearer = token(&self.key, PERSON, scope, roles);
        let response = reqwest::Client::new()
            .request(method, format!("{}{route}", self.base))
            .bearer_auth(bearer)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body = response.json().await.unwrap_or(Value::Null);
        (status, body)
    }

    /// Calls the route that reads the CDR twice.
    async fn read_twice(&self) -> (StatusCode, Value) {
        self.send(
            http::Method::GET,
            "/work_plan_execution",
            "user/execution-*.s",
            &[],
        )
        .await
    }

    /// Returns how many exchanges the authorization server received.
    async fn exchanges(&self) -> usize {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == "/token")
            .count()
    }

    /// Returns how many calls reached the CDR.
    async fn cdr_calls(&self) -> usize {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path().starts_with("/openehr"))
            .count()
    }
}

/// Returns the codes of the problem `body`.
fn codes(body: &Value) -> Vec<String> {
    body["codes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|code| code["code"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn a_settings_read_answers_with_no_ceiling_and_no_exchange() {
    let case = Case::start(None).await;
    case.exchanging(None).await;
    let (status, _body) = case
        .send(
            http::Method::GET,
            "/setting",
            "user/admin-setting.s",
            &["ferrotask-admin"],
        )
        .await;
    assert_eq!(StatusCode::OK, status);
    assert_eq!(0, case.exchanges().await, "no exchange for the settings");
}

#[tokio::test]
async fn a_settings_change_request_answers_with_no_ceiling_and_no_exchange() {
    let case = Case::start(None).await;
    case.exchanging(None).await;
    let (status, _body) = case
        .send(
            http::Method::POST,
            "/change_request",
            "user/admin-change_request.c",
            &["ferrotask-admin"],
        )
        .await;
    assert_eq!(StatusCode::OK, status);
    assert_eq!(
        0,
        case.exchanges().await,
        "no exchange for a change request"
    );
}

#[tokio::test]
async fn a_route_that_calls_the_cdr_twice_exchanges_once() {
    let case = Case::start(Some("user/ehr-*.r")).await;
    case.exchanging(None).await;
    let (status, body) = case.read_twice().await;
    assert_eq!(StatusCode::OK, status, "{body}");
    assert_eq!(1, case.exchanges().await, "one exchange for the request");
    assert_eq!(2, case.cdr_calls().await);
}

#[tokio::test]
async fn every_cdr_call_is_recorded_in_the_persons_name() {
    let case = Case::start(Some("user/ehr-*.r")).await;
    case.exchanging(None).await;
    let (status, body) = case.read_twice().await;
    assert_eq!(StatusCode::OK, status, "{body}");
    let records = case.records.records();
    assert_eq!(2, records.len());
    for record in records {
        assert_eq!(PERSON, record.accessor.subject);
        assert_eq!(Some(ISSUER), record.accessor.issuer.as_deref());
    }
}

#[tokio::test]
async fn a_route_that_calls_the_cdr_with_no_ceiling_answers_502_p_cdr() {
    let case = Case::start(None).await;
    case.exchanging(None).await;
    let (status, body) = case.read_twice().await;
    assert_eq!(StatusCode::BAD_GATEWAY, status, "{body}");
    assert_eq!(vec!["P-CDR".to_owned()], codes(&body), "{body}");
    assert_eq!(0, case.exchanges().await);
    assert_eq!(0, case.cdr_calls().await, "nothing reaches the CDR");
}

#[tokio::test]
async fn a_foreign_issuer_is_refused_403_on_a_route_that_calls_the_cdr() {
    let case = Case::start_for("https://elsewhere.ferrotask.test", Some("user/ehr-*.r")).await;
    case.exchanging(None).await;
    let (status, body) = case.read_twice().await;
    assert_eq!(StatusCode::FORBIDDEN, status, "{body}");
    assert_eq!(vec!["P-FORBIDDEN".to_owned()], codes(&body), "{body}");
    assert_eq!(0, case.exchanges().await);
    assert_eq!(0, case.cdr_calls().await);
}

#[tokio::test]
async fn a_refused_exchange_keeps_its_upstream_status() {
    let case = Case::start(Some("user/ehr-*.r")).await;
    case.exchanging(Some(
        ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant"})),
    ))
    .await;
    let (status, body) = case.read_twice().await;
    assert_eq!(StatusCode::BAD_GATEWAY, status, "{body}");
    assert_eq!(vec!["P-CDR".to_owned()], codes(&body), "{body}");
    assert_eq!(Some(400), body["upstream_status"].as_u64(), "{body}");
    assert_eq!(
        1,
        case.exchanges().await,
        "the refusal is kept for the request"
    );
    assert_eq!(0, case.cdr_calls().await);
}

// NOTE: RFC 6749 §5.2: `invalid_scope` is a scope the server does not grant, here one of the ceiling.
#[tokio::test]
async fn an_exchange_refused_for_its_scope_names_the_ceiling() {
    let case = Case::start(Some("user/composition-*.cr user/aql-*.crs")).await;
    case.exchanging(Some(
        ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_scope"})),
    ))
    .await;
    let (status, body) = case.read_twice().await;
    assert_eq!(StatusCode::BAD_GATEWAY, status, "{body}");
    let detail = body["detail"].as_str().unwrap();
    assert!(detail.contains("scope_ceiling"), "{body}");
    assert!(detail.contains("docs/deployment.md"), "{body}");
}
