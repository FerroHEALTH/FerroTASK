// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The service identity's client credentials token reaches the CDR as a
//! bearer credential, and a token the CDR refuses is replaced once
//! (`docs/architecture.md` section 9.5).

use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::credentials::ServiceToken;
use ferrotask_engine::cdr::{CdrPort, Subject};
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::{Moving, config};

/// A token answer of RFC 6749 §5.1 carrying `token`.
fn issued(token: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(
        format!(r#"{{"access_token":"{token}","token_type":"Bearer","expires_in":300}}"#),
        "application/json",
    )
}

#[tokio::test]
async fn the_service_token_is_sent_and_renewed_once_after_a_401() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains("grant_type=client_credentials"))
        .respond_with(issued("service-token-1"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(issued("service-token-2"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .and(header("authorization", "Bearer service-token-2"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let endpoint = Endpoint::Token(url::Url::parse(&format!("{}/token", server.uri())).unwrap());
    let token = ServiceToken::new(ClientCredentials::new(
        endpoint,
        "ferrotask-service".to_owned(),
        "test-secret".to_owned().into(),
    ))
    .unwrap();
    let moving = Moving::default();
    moving.set(Some(&format!("{}/openehr/v1", server.uri())));
    let cdr = ItsRestCdr::new(&config(), moving.location(), token).unwrap();
    let found = cdr
        .ehr_of(&Subject::new("synthetic-subject-1", "ferrotask.test"))
        .await
        .unwrap();
    assert_eq!(None, found, "the renewed token is accepted");
    let tokens = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|request| request.url.path() == "/token")
        .count();
    assert_eq!(2, tokens, "one fetch, one renewal after the 401");
}
