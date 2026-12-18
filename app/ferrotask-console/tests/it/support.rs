// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the tests share: a console on a `wiremock` FerroTASK server, a
//! `wiremock` OpenID Provider that signs ID Tokens with an ML-DSA-65 key the
//! case generates, an operator signed in through the code flow, and one
//! request through the console.

use std::collections::BTreeMap;

use axum::body::Body;
use ferrohealth_smart::client::assertion::{AssertionKey, jwk_set};
use ferrotask_console::config::Config;
use ferrotask_console::server::router;
use http::{Request, Response, StatusCode};
use serde::Serialize;
use tower::ServiceExt as _;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A console, the FerroTASK server it calls and the provider it signs in
/// at.
pub(crate) struct Console {
    /// The console's service.
    service: axum::Router,
    /// The state the service runs on.
    state: ferrotask_console::server::ConsoleState,
    /// The FerroTASK server the console calls.
    pub(crate) ferrotask: MockServer,
    /// The OpenID Provider operators sign in at.
    provider: MockServer,
    /// The provider's signing key.
    key: AssertionKey,
}

/// The synthetic access token of the first test operator.
pub(crate) const FIRST_TOKEN: &str = "synthetic-access-token-first";

/// The synthetic access token of the second test operator.
pub(crate) const SECOND_TOKEN: &str = "synthetic-access-token-second";

/// The console's client id at the provider.
const CLIENT_ID: &str = "ferrotask-console";

/// The console's redirection endpoint, on loopback.
const REDIRECT_URI: &str = "http://127.0.0.1:3000/auth/callback";

/// The claims of a synthetic ID Token (OpenID Connect Core 1.0 §2).
#[derive(Serialize)]
struct IdToken<'a> {
    iss: &'a str,
    sub: String,
    aud: &'a str,
    exp: i64,
    iat: i64,
    nonce: &'a str,
    name: &'a str,
}

/// How the console authenticates at the provider's token endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Authentication {
    /// A public client, which names its `client_id` alone.
    Public,
    /// A confidential client signing an RFC 7523 assertion with its own
    /// ML-DSA-65 key (SMART App Launch 2.2.0, Client Authentication:
    /// Asymmetric).
    PrivateKeyJwt,
}

/// The `kid` the console's own key is registered under.
pub(crate) const CONSOLE_KID: &str = "synthetic-console-key-1";

/// A fresh ML-DSA-65 private key as PKCS #8 PEM.
pub(crate) fn ml_dsa_pem() -> String {
    rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65)
        .expect("the test step succeeds")
        .serialize_pem()
}

/// The RFC 8414 metadata of the provider at `issuer`, offering
/// `methods` at its token endpoint with `algorithms` for an assertion.
pub(crate) fn metadata(issuer: &str, methods: &[&str], algorithms: &[&str]) -> String {
    serde_json::to_string(&Metadata {
        issuer,
        authorization_endpoint: format!("{issuer}/authorize"),
        token_endpoint: format!("{issuer}/token"),
        jwks_uri: format!("{issuer}/jwks"),
        response_types_supported: &["code"],
        token_endpoint_auth_methods_supported: methods,
        token_endpoint_auth_signing_alg_values_supported: algorithms,
    })
    .expect("the test step succeeds")
}

/// The members of RFC 8414 metadata the console reads.
#[derive(Serialize)]
struct Metadata<'a> {
    issuer: &'a str,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    response_types_supported: &'a [&'a str],
    token_endpoint_auth_methods_supported: &'a [&'a str],
    token_endpoint_auth_signing_alg_values_supported: &'a [&'a str],
}

impl Console {
    /// Starts a FerroTASK stand-in, a provider and a console that uses
    /// both, the console a public client.
    pub(crate) async fn start() -> Self {
        Self::start_with(Authentication::Public).await
    }

    /// Starts a FerroTASK stand-in, a provider and a console that uses
    /// both, the console authenticating by `authentication`.
    pub(crate) async fn start_with(authentication: Authentication) -> Self {
        let ferrotask = MockServer::start().await;
        let provider = MockServer::start().await;
        let key = AssertionKey::from_pem(
            ml_dsa_pem().as_bytes(),
            None,
            Some(String::from("synthetic-1")),
        )
        .expect("the test step succeeds");
        Mock::given(method("GET"))
            .and(path("/jwks"))
            .respond_with(ResponseTemplate::new(200).set_body_string(jwk_set(&[&key]).to_string()))
            .mount(&provider)
            .await;
        let issuer = provider.uri();
        let text = format!(
            "[server]\nlisten = \"127.0.0.1:0\"\n\n\
             [ferrotask]\nbase_url = \"{}/\"\n\n\
             [session]\nsecure_cookie = false\n\n\
             [oidc]\nissuer = \"{issuer}\"\n\
             authorization_endpoint = \"{issuer}/authorize\"\n\
             token_endpoint = \"{issuer}/token\"\n\
             jwks_uri = \"{issuer}/jwks\"\n\
             client_id = \"{CLIENT_ID}\"\n\
             redirect_uri = \"{REDIRECT_URI}\"\n{}\n\
             [oidc.launch]\naudience = \"{}\"\n",
            ferrotask.uri(),
            client_key(&provider, authentication).await,
            ferrotask.uri(),
        );
        let settings = Config::from_sources(Some(&text), &BTreeMap::new())
            .expect("the test step succeeds")
            .resolve()
            .expect("the test step succeeds");
        let state = ferrotask_console::server::ConsoleState::new(settings)
            .await
            .expect("the test step succeeds");
        Self {
            service: router(state.clone()),
            state,
            ferrotask,
            provider,
            key,
        }
    }

    /// Signs the operator `name` in through the standalone launch, the
    /// provider granting the access token `token`, and answers the session
    /// cookie's `name=value` pair.
    pub(crate) async fn sign_in(&self, name: &str, token: &str) -> String {
        self.sign_in_through("/login", name, token, "").await.0
    }

    /// Signs the operator `name` in from the launch at `start`, the
    /// provider granting the access token `token` with the further token
    /// answer members `context`, and answers the session cookie's
    /// `name=value` pair, the authorization request's query and the
    /// address the sign-in lands on.
    pub(crate) async fn sign_in_through(
        &self,
        start: &str,
        name: &str,
        token: &str,
        context: &str,
    ) -> (String, BTreeMap<String, String>, String) {
        let (begun, _) = self
            .send(
                Request::get(start)
                    .body(Body::empty())
                    .expect("the test step succeeds"),
            )
            .await;
        assert_eq!(StatusCode::SEE_OTHER, begun.status(), "the sign-in begins");
        let location = url::Url::parse(header(&begun, "location")).expect("the test step succeeds");
        assert_eq!(
            format!("{}/authorize", self.provider.uri()),
            format!(
                "{}{}",
                location.origin().ascii_serialization(),
                location.path()
            ),
            "the sign-in goes to the authorization endpoint"
        );
        let query: BTreeMap<String, String> = location.query_pairs().into_owned().collect();
        let pair = |name: &str| query.get(name).cloned().unwrap_or_default();
        let pending = first_cookie(&begun);
        let now = jiff::Timestamp::now().as_second();
        let issuer = self.provider.uri();
        let nonce = pair("nonce");
        let id_token = self
            .key
            .sign(
                "JWT",
                &IdToken {
                    iss: &issuer,
                    sub: format!("{name}-subject"),
                    aud: CLIENT_ID,
                    exp: now + 600,
                    iat: now,
                    nonce: &nonce,
                    name,
                },
            )
            .expect("the test step succeeds");
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"access_token":"{token}","token_type":"Bearer","expires_in":3600,"scope":"openid","id_token":"{id_token}"{context}}}"#
            )))
            .up_to_n_times(1)
            .mount(&self.provider)
            .await;
        let (completed, _) = self
            .send(
                Request::get(format!(
                    "/auth/callback?code=synthetic-code&state={}",
                    pair("state")
                ))
                .header("cookie", pending)
                .body(Body::empty())
                .expect("the test step succeeds"),
            )
            .await;
        assert_eq!(
            StatusCode::SEE_OTHER,
            completed.status(),
            "the sign-in completes"
        );
        let cookie = completed
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find(|cookie| cookie.contains("_session=") && !cookie.contains("Max-Age=0"))
            .and_then(|cookie| cookie.split(';').next())
            .map(str::to_owned)
            .expect("a session cookie");
        (cookie, query, header(&completed, "location").to_owned())
    }

    /// Whether the session of `cookie` keeps a launch context.
    pub(crate) fn keeps_context(&self, cookie: &str) -> bool {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            "cookie",
            http::HeaderValue::from_str(cookie).expect("the test step succeeds"),
        );
        match self
            .state
            .sessions()
            .held(&headers)
            .expect("the test step succeeds")
            .value
        {
            ferrohealth_session::record::Held::SignedIn(session) => !session.context().is_empty(),
            _ => panic!("no live session"),
        }
    }
    /// The provider's issuer identifier.
    pub(crate) fn issuer(&self) -> String {
        self.provider.uri()
    }

    /// The form bodies of every token request the provider received.
    pub(crate) async fn token_requests(&self) -> Vec<String> {
        self.provider
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|request| request.method.as_str() == "POST" && request.url.path() == "/token")
            .map(|request| String::from_utf8(request.body).expect("the test step succeeds"))
            .collect()
    }

    /// Serves the console on a loopback port for a browser, and answers its
    /// origin and the task that serves it.
    pub(crate) async fn serve(&self) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let origin = format!(
            "http://{}",
            listener.local_addr().expect("the port it bound")
        );
        let service = self.service.clone();
        let served = tokio::spawn(async move {
            axum::serve(listener, service)
                .await
                .expect("the console serves");
        });
        (origin, served)
    }

    /// Sends `request` through the console and reads the whole answer.
    pub(crate) async fn send(&self, request: Request<Body>) -> (Response<()>, String) {
        let response = self
            .service
            .clone()
            .oneshot(request)
            .await
            .expect("the test step succeeds");
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX)
            .await
            .expect("the test step succeeds");
        (
            Response::from_parts(parts, ()),
            String::from_utf8(bytes.to_vec()).expect("the test step succeeds"),
        )
    }

    /// A `GET` of `path` with the session `cookie`.
    pub(crate) async fn get(&self, path: &str, cookie: &str) -> (Response<()>, String) {
        self.send(
            Request::get(path)
                .header("cookie", cookie)
                .body(Body::empty())
                .expect("the test step succeeds"),
        )
        .await
    }

    /// A form `POST` of `form` to `path` from the console's own page, with
    /// the session `cookie`.
    pub(crate) async fn post(
        &self,
        path: &str,
        cookie: &str,
        form: &[(&str, &str)],
    ) -> (Response<()>, String) {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        self.send(
            Request::post(path)
                .header("cookie", cookie)
                .header("sec-fetch-site", "same-origin")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .expect("the test step succeeds"),
        )
        .await
    }
}

/// The `[oidc]` keys of the console's client authentication by
/// `authentication`, with the metadata `provider` answers for it.
async fn client_key(provider: &MockServer, authentication: Authentication) -> String {
    match authentication {
        Authentication::Public => String::new(),
        Authentication::PrivateKeyJwt => {
            Mock::given(method("GET"))
                .and(path("/.well-known/oauth-authorization-server"))
                .respond_with(ResponseTemplate::new(200).set_body_string(metadata(
                    &provider.uri(),
                    &["private_key_jwt"],
                    &["ML-DSA-65"],
                )))
                .mount(provider)
                .await;
            format!(
                "private_key = '''\n{}'''\nkid = \"{CONSOLE_KID}\"\n",
                ml_dsa_pem()
            )
        }
    }
}

/// The value of the header `name` on `response`, or an empty string.
pub(crate) fn header<'a>(response: &'a Response<()>, name: &str) -> &'a str {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

/// The bearer authorization of `token`.
pub(crate) fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

/// An RFC 9457 problem the server answers with `status`, carrying a detail
/// and a violation the console must not draw as text of the server's.
pub(crate) fn problem(status: u16, violations: &[&str]) -> ResponseTemplate {
    let lines = violations
        .iter()
        .map(|line| format!("\"{line}\""))
        .collect::<Vec<_>>()
        .join(",");
    ResponseTemplate::new(status)
        .insert_header("content-type", "application/problem+json")
        .set_body_string(format!(
            r#"{{"type":"https://ferrotask.eu/problems/synthetic","title":"Synthetic server title","status":{status},"detail":"{SERVER_DETAIL}","violations":[{lines}]}}"#
        ))
}

/// An RFC 9457 problem the server answers with `status`, naming `codes` of
/// the `openehr_proc` terminology and carrying a detail no page may show.
pub(crate) fn coded_problem(status: u16, codes: &[&str]) -> ResponseTemplate {
    let codes = codes
        .iter()
        .map(|code| format!(r#"{{"terminology":"openehr_proc","code":"{code}"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    ResponseTemplate::new(status)
        .insert_header("content-type", "application/problem+json")
        .set_body_string(format!(
            r#"{{"type":"https://ferrotask.eu/problems/synthetic","title":"Synthetic server title","status":{status},"detail":"{SERVER_DETAIL}","codes":[{codes}],"violations":["synthetic-rule /synthetic/path: {SERVER_DETAIL}"]}}"#
        ))
}

/// The detail every synthetic problem carries, which no page may show.
pub(crate) const SERVER_DETAIL: &str = "synthetic server detail text";

/// Asserts `body` carries no part of a server's error body.
pub(crate) fn assert_no_error_body(body: &str) {
    assert!(
        !body.contains(SERVER_DETAIL),
        "the page draws the server's detail"
    );
    assert!(
        !body.contains("Synthetic server title"),
        "the page draws the server's title"
    );
    assert!(
        !body.contains("ferrotask.eu/problems"),
        "the page draws the server's problem type"
    );
}

/// The `name=value` pair of the first cookie `response` sets.
fn first_cookie(response: &Response<()>) -> String {
    header(response, "set-cookie")
        .split(';')
        .next()
        .expect("a cookie")
        .to_owned()
}

/// The addresses of the navigation entries `body` marks as the current
/// page, in the order the page draws them.
pub(crate) fn marked_entries(body: &str) -> Vec<&str> {
    current_links(body, "fui-nav-entry")
}

/// The addresses of the operations sub-navigation's tabs `body` marks as
/// the current page.
pub(crate) fn current_tabs(body: &str) -> Vec<&str> {
    current_links(body, "fui-tab")
}

/// The addresses of the links of `class` that `body` marks as the current
/// page, in the order the page draws them.
fn current_links<'a>(body: &'a str, class: &str) -> Vec<&'a str> {
    let class = format!("class=\"{class}\"");
    body.split("<a href=\"")
        .skip(1)
        .filter_map(|anchor| {
            let tag = anchor.split_once('>')?.0;
            (tag.contains("aria-current=\"page\"") && tag.contains(class.as_str()))
                .then(|| tag.split_once('"').map(|(href, _)| href))
                .flatten()
        })
        .collect()
}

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
pub(crate) async fn smart_configuration(base: &MockServer, server: &str) {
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

impl Console {
    /// Starts a standalone sign-in and answers the cookie of the sign-in it
    /// leaves pending, as `name=value`.
    pub(crate) async fn begin_sign_in(&self) -> String {
        let (begun, _) = self
            .send(
                Request::get(ferrohealth_session::paths::LOGIN)
                    .body(Body::empty())
                    .expect("the test step succeeds"),
            )
            .await;
        assert_eq!(StatusCode::SEE_OTHER, begun.status(), "the sign-in begins");
        first_cookie(&begun)
    }
}
