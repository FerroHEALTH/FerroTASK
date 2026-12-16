// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS Hooks client JWT: checked against the client its `iss` names,
//! and refused without a public URL or a readable key set.

use super::{PUBLIC, ml_dsa};
use ferrohealth_smart::client::assertion::{AssertionKey, jwk_set};
use ferrohealth_smart::resource::cds_hooks::{CdsRefusal, Endpoint};
use ferrohealth_smart::sender::replay::MemoryReplayStore;
use ferrotask_operator_api::settings::schema::CdsClient;
use ferrotask_server::smart::cds::{CdsCheck, CdsTrust, Clients};
use http::StatusCode;
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The trusted clients a case lists.
struct Listed(Vec<CdsClient>);

impl Clients for Listed {
    fn clients(&self) -> Vec<CdsClient> {
        self.0.clone()
    }
}

/// Returns a CDS client JWT of `key`, from `iss` to `aud` (CDS Hooks 2.0.1,
/// Trusting CDS Clients).
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn client_jwt(key: &AssertionKey, iss: &str, aud: &str) -> String {
    let now = jiff::Timestamp::now().as_second();
    let claims = serde_json::json!({
        "iss": iss, "aud": aud, "iat": now, "exp": now + 60,
        "jti": format!("jti-{}", jiff::Timestamp::now().as_nanosecond()),
    });
    key.sign("JWT", &claims).unwrap()
}

/// A CDS client trusted by `iss` with its key set at `jwks_uri`.
fn trusted(iss: &str, jwks_uri: &str) -> CdsClient {
    CdsClient {
        iss: iss.to_owned(),
        jku: Vec::new(),
        jwks_uri: Some(jwks_uri.to_owned()),
        clock_tolerance_seconds: 30,
        language: None,
        algorithms: None,
    }
}

#[tokio::test]
async fn a_cds_client_jwt_is_checked_against_the_client_its_iss_names() {
    let stub = MockServer::start().await;
    let one = ml_dsa("epd-a-1");
    let two = ml_dsa("epd-b-1");
    Mock::given(method("GET"))
        .and(path("/a/jwks"))
        .respond_with(ResponseTemplate::new(200).set_body_json(jwk_set(&[&one])))
        .mount(&stub)
        .await;
    Mock::given(method("GET"))
        .and(path("/b/jwks"))
        .respond_with(ResponseTemplate::new(200).set_body_json(jwk_set(&[&two])))
        .mount(&stub)
        .await;
    let (a, b) = ("https://epd-a.example", "https://epd-b.example");
    let clients = Listed(vec![
        trusted(a, &format!("{}/a/jwks", stub.uri())),
        trusted(b, &format!("{}/b/jwks", stub.uri())),
    ]);
    let trust = CdsTrust::new(
        Some(PUBLIC.to_owned()),
        Arc::new(clients),
        Arc::new(MemoryReplayStore::with_capacity(16)),
    );
    let endpoint = Endpoint::Service(String::from("sepsis"));
    let aud = trust.audience(&endpoint).unwrap();
    assert_eq!(aud, format!("{PUBLIC}/cds-services/sepsis"));
    let from_a = client_jwt(&one, a, &aud);
    let client = trust.verify(&from_a, &endpoint).await.unwrap();
    assert_eq!(client.issuer(), a);
    let replayed = trust.verify(&from_a, &endpoint).await.unwrap_err();
    assert!(
        matches!(replayed, CdsCheck::Refused(CdsRefusal::Replayed)),
        "{replayed:?}"
    );
    assert_eq!(replayed.status(), StatusCode::UNAUTHORIZED);
    let from_b = client_jwt(&two, b, &aud);
    assert_eq!(trust.verify(&from_b, &endpoint).await.unwrap().issuer(), b);
    // NOTE: CDS Hooks 2.0.1, Trusting CDS Clients: each client's JWT verifies only with its own key set.
    let a_signed_as_b = client_jwt(&one, b, &aud);
    let refused = trust.verify(&a_signed_as_b, &endpoint).await.unwrap_err();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED, "{refused:?}");
    let stranger = client_jwt(&one, "https://epd-c.example", &aud);
    let refused = trust.verify(&stranger, &endpoint).await.unwrap_err();
    assert!(
        matches!(refused, CdsCheck::Refused(CdsRefusal::Issuer)),
        "{refused:?}"
    );
    let elsewhere = client_jwt(&one, a, &format!("{PUBLIC}/cds-services/other"));
    let refused = trust.verify(&elsewhere, &endpoint).await.unwrap_err();
    assert!(
        matches!(refused, CdsCheck::Refused(CdsRefusal::Audience)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_cds_client_whose_key_set_cannot_be_read_answers_503() {
    let stub = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/a/jwks"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&stub)
        .await;
    let a = "https://epd-a.example";
    let trust = CdsTrust::new(
        Some(PUBLIC.to_owned()),
        Arc::new(Listed(vec![trusted(a, &format!("{}/a/jwks", stub.uri()))])),
        Arc::new(MemoryReplayStore::with_capacity(16)),
    );
    let endpoint = Endpoint::Service(String::from("sepsis"));
    let jwt = client_jwt(&ml_dsa("epd-a-1"), a, &trust.audience(&endpoint).unwrap());
    let refused = trust.verify(&jwt, &endpoint).await.unwrap_err();
    assert_eq!(
        refused.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "{refused:?}"
    );
}

#[tokio::test]
async fn without_a_public_url_no_cds_client_jwt_is_admitted() {
    let trust = CdsTrust::new(
        None,
        Arc::new(Listed(Vec::new())),
        Arc::new(MemoryReplayStore::with_capacity(16)),
    );
    let endpoint = Endpoint::Discovery;
    let jwt = client_jwt(&ml_dsa("k"), "https://epd-a.example", PUBLIC);
    let refused = trust.verify(&jwt, &endpoint).await.unwrap_err();
    assert!(matches!(refused, CdsCheck::NoPublicUrl));
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
}
