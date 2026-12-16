// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's client authentication at its authorization server: an
//! RFC 7523 `private_key_jwt` assertion on every token request, and the
//! refusals of a key the console cannot use.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ferrohealth_session::config::ConfigError;
use ferrotask_console::config::Config;
use ferrotask_console::config::error::Error;
use ferrotask_console::server::{ConsoleState, StateError};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::{Authentication, CONSOLE_KID, Console, FIRST_TOKEN, metadata, ml_dsa_pem};

/// The members of a client assertion's JOSE header a test reads.
#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
}

/// The claims of a client assertion a test reads (RFC 7523 §3).
#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: String,
    jti: String,
}

/// The base64url `part` of a compact JWS, read as `T`.
fn decoded<T: DeserializeOwned>(part: &str) -> T {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).expect("base64url"))
        .expect("a JSON object")
}

/// The configuration of a console at the provider `issuer`, with the
/// client authentication `keys`.
fn config(issuer: &str, keys: &str) -> Config {
    let text = format!(
        "[session]\nsecure_cookie = false\n\n\
         [oidc]\nissuer = \"{issuer}\"\n\
         client_id = \"ferrotask-console\"\n\
         redirect_uri = \"http://127.0.0.1:3000/auth/callback\"\n{keys}\n\
         [oidc.launch]\naudience = \"https://ferrotask.example.org\"\n"
    );
    Config::from_sources(Some(&text), &BTreeMap::new()).expect("the configuration reads")
}

/// The private key `[oidc]` keys of a fresh ML-DSA-65 key.
fn private_key() -> String {
    format!(
        "private_key = '''\n{}'''\nkid = \"{CONSOLE_KID}\"\n",
        ml_dsa_pem()
    )
}

/// Starts a console at a provider whose metadata offers `methods` with
/// `algorithms`, and answers the refusal of its relying party.
async fn refused_provider(methods: &[&str], algorithms: &[&str]) -> ConfigError {
    let provider = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/.well-known/oauth-authorization-server"))
        .respond_with(ResponseTemplate::new(200).set_body_string(metadata(
            &provider.uri(),
            methods,
            algorithms,
        )))
        .mount(&provider)
        .await;
    let settings = config(&provider.uri(), &private_key())
        .resolve()
        .expect("the section checks");
    match ConsoleState::new(settings).await {
        Err(StateError::Provider { source }) => *source,
        Err(other) => panic!("another refusal: {other}"),
        Ok(_) => panic!("the console starts"),
    }
}

// NOTE: SMART App Launch 2.2.0, Client Authentication: Asymmetric, and RFC 7523 §3: the
// token request carries a signed assertion whose iss and sub are the client and whose aud is the issuer.
#[tokio::test]
async fn the_code_exchange_carries_a_private_key_jwt_assertion() {
    let console = Console::start_with(Authentication::PrivateKeyJwt).await;
    console.sign_in("Operator One", FIRST_TOKEN).await;
    let requests = console.token_requests().await;
    assert_eq!(1, requests.len(), "one code exchange");
    let form: BTreeMap<String, String> = url::form_urlencoded::parse(requests[0].as_bytes())
        .into_owned()
        .collect();
    assert_eq!(
        Some("urn:ietf:params:oauth:client-assertion-type:jwt-bearer"),
        form.get("client_assertion_type").map(String::as_str)
    );
    assert!(!form.contains_key("client_secret"), "no client secret");
    let assertion = form.get("client_assertion").expect("an assertion");
    let parts: Vec<&str> = assertion.split('.').collect();
    assert_eq!(3, parts.len(), "a compact JWS");
    let header: Header = decoded(parts[0]);
    assert_eq!("ML-DSA-65", header.alg);
    assert_eq!(CONSOLE_KID, header.kid);
    let claims: Claims = decoded(parts[1]);
    assert_eq!("ferrotask-console", claims.iss);
    assert_eq!("ferrotask-console", claims.sub);
    assert_eq!(console.issuer(), claims.aud);
    assert!(!claims.jti.is_empty(), "a jti");
}

// NOTE: RFC 8414 §2: a provider that does not list private_key_jwt does not take the assertion.
#[tokio::test]
async fn a_provider_that_does_not_offer_private_key_jwt_is_refused() {
    assert!(matches!(
        refused_provider(&["client_secret_basic"], &["ML-DSA-65"]).await,
        ConfigError::PrivateKeyJwtNotOffered
    ));
}

// NOTE: RFC 8414 §2: the provider lists the algorithms it takes an assertion signed with.
#[tokio::test]
async fn a_provider_that_takes_no_algorithm_the_key_signs_with_is_refused() {
    assert!(matches!(
        refused_provider(&["private_key_jwt"], &["RS256", "ES256"]).await,
        ConfigError::NoSigningAlgorithm
    ));
}

// NOTE: SMART App Launch 2.2.0, Client Authentication: a client authenticates one way.
#[test]
fn a_client_secret_beside_a_private_key_is_refused() {
    let keys = format!("client_secret = \"invented-secret\"\n{}", private_key());
    let refused = config("https://idp.example.org", &keys)
        .resolve()
        .expect_err("two client authentications");
    assert!(
        matches!(
            &refused,
            Error::Session(source) if matches!(**source, ConfigError::TwoClientAuthentications)
        ),
        "{refused}"
    );
}

#[test]
fn a_private_key_that_signs_nothing_is_refused() {
    let keys =
        "private_key = '''\n-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n'''\n";
    let refused = config("https://idp.example.org", keys)
        .resolve()
        .expect_err("no key");
    assert!(
        matches!(
            &refused,
            Error::Session(source) if matches!(**source, ConfigError::Key(_))
        ),
        "{refused}"
    );
}
