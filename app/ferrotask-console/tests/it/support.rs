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

impl Console {
    /// Starts a FerroTASK stand-in, a provider and a console that uses
    /// both.
    pub(crate) async fn start() -> Self {
        let ferrotask = MockServer::start().await;
        let provider = MockServer::start().await;
        let pem = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65)
            .expect("the test step succeeds")
            .serialize_pem();
        let key = AssertionKey::from_pem(pem.as_bytes(), None, Some(String::from("synthetic-1")))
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
             redirect_uri = \"{REDIRECT_URI}\"\n",
            ferrotask.uri()
        );
        let settings = Config::from_sources(Some(&text), &BTreeMap::new())
            .expect("the test step succeeds")
            .resolve()
            .expect("the test step succeeds");
        let state = ferrotask_console::server::ConsoleState::new(settings)
            .await
            .expect("the test step succeeds");
        Self {
            service: router(state),
            ferrotask,
            provider,
            key,
        }
    }

    /// Signs the operator `name` in through the code flow, the provider
    /// granting the access token `token`, and answers the session cookie's
    /// `name=value` pair.
    pub(crate) async fn sign_in(&self, name: &str, token: &str) -> String {
        let (begun, _) = self
            .send(
                Request::get("/login")
                    .body(Body::empty())
                    .expect("the test step succeeds"),
            )
            .await;
        assert_eq!(StatusCode::SEE_OTHER, begun.status(), "the sign-in begins");
        let location = url::Url::parse(header(&begun, "location")).expect("the test step succeeds");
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
                r#"{{"access_token":"{token}","token_type":"Bearer","expires_in":3600,"scope":"openid","id_token":"{id_token}"}}"#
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
        completed
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find(|cookie| cookie.contains("_session=") && !cookie.contains("Max-Age=0"))
            .and_then(|cookie| cookie.split(';').next())
            .map(str::to_owned)
            .expect("a session cookie")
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
