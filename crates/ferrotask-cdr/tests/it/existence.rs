// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reference CDR's EHR existence check (`docs/architecture.md` section
//! 8.5): the path below the extensions base, the repeated `ehr_id`
//! parameter, the three statuses, a `404` read as no check, and refusals
//! that keep no body.

use ferrotask_cdr::error::{CdrError, Operation, Refusal};
use ferrotask_cdr::existence::{Existence, ExistenceAnswer};
use ferrotask_engine::cdr::EhrId;
use http::StatusCode;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::{EHR, TOKEN, adapter};

/// A second invented EHR id.
const DELETED: &str = "0196f1f4-8c3a-7d2e-9b1a-3c5d7e9f1a2b";

/// A third invented EHR id.
const UNKNOWN: &str = "3fa85f64-5717-4562-b3fc-2c963f66afa6";

/// The check's path on a server whose ITS-REST base is `/openehr/v1`.
const CHECK: &str = "/extensions/v1/admin/ehr-existence";

fn ids() -> Vec<EhrId> {
    [EHR, DELETED, UNKNOWN]
        .into_iter()
        .map(EhrId::new)
        .collect()
}

#[tokio::test]
async fn the_check_reads_each_status_in_the_order_asked() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(CHECK))
        .and(query_param("ehr_id", EHR))
        .and(query_param("ehr_id", DELETED))
        .and(query_param("ehr_id", UNKNOWN))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(
                r#"{{"ehrs":[{{"ehr_id":"{EHR}","status":"exists"}},{{"ehr_id":"{DELETED}","status":"deleted","deleted_at":"2026-12-01T09:15:00.123456Z","audit_reference":"0196f1f4-8c3b-7a10-8f2e-4d6c8b0a2e4f"}},{{"ehr_id":"{UNKNOWN}","status":"unknown"}}]}}"#
            ),
            "application/json",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let answer = adapter(&server.uri()).ehr_existence(&ids()).await.unwrap();
    assert_eq!(
        answer,
        ExistenceAnswer::Answered(vec![
            Existence::Exists,
            Existence::Deleted {
                deleted_at: Some("2026-12-01T09:15:00.123456Z".to_owned()),
                audit_reference: Some("0196f1f4-8c3b-7a10-8f2e-4d6c8b0a2e4f".to_owned()),
            },
            Existence::Unknown,
        ])
    );
}

#[tokio::test]
async fn a_404_on_the_route_is_a_cdr_without_the_check() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(CHECK))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let answer = adapter(&server.uri()).ehr_existence(&ids()).await.unwrap();
    assert_eq!(answer, ExistenceAnswer::Unsupported);
}

#[tokio::test]
async fn a_403_is_a_refusal_naming_no_body() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(CHECK))
        .respond_with(ResponseTemplate::new(403).set_body_string(format!("no scope for {EHR}")))
        .mount(&server)
        .await;
    let error = adapter(&server.uri())
        .ehr_existence(&ids())
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::FORBIDDEN));
    assert_eq!(error.class(), Some(Refusal::Forbidden));
    assert!(!error.to_string().contains(EHR));
}

#[tokio::test]
async fn an_answer_that_skips_an_id_is_not_read() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(CHECK))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(r#"{{"ehrs":[{{"ehr_id":"{EHR}","status":"exists"}}]}}"#),
            "application/json",
        ))
        .mount(&server)
        .await;
    let error = adapter(&server.uri())
        .ehr_existence(&ids())
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        CdrError::Unread {
            operation: Operation::EhrExistence,
            ..
        }
    ));
}

#[tokio::test]
async fn a_check_names_one_to_a_hundred_ids() {
    let cdr = adapter("https://cdr.invalid");
    assert!(matches!(
        cdr.ehr_existence(&[]).await,
        Err(CdrError::Request { .. })
    ));
    let many: Vec<EhrId> = (0..101).map(|n| EhrId::new(format!("id-{n}"))).collect();
    assert!(matches!(
        cdr.ehr_existence(&many).await,
        Err(CdrError::Request { .. })
    ));
}

#[tokio::test]
async fn the_privacy_identity_asks_only_for_the_existence_scope_with_a_client_assertion() {
    use ferrohealth_smart::client::assertion::AssertionKey;
    use ferrohealth_smart::client::{ClientCredentials, Endpoint};
    use ferrohealth_smart::scope::ScopeSet;
    use ferrotask_cdr::adapter::ItsRestCdr;
    use ferrotask_cdr::credentials::ServiceToken;
    use wiremock::matchers::body_string_contains;

    use crate::support::{Moving, config};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains("grant_type=client_credentials"))
        .and(body_string_contains("scope=__ferroehr.ehr_existence"))
        .and(body_string_contains(
            "client_assertion_type=urn%3Aietf%3Aparams%3Aoauth%3Aclient-assertion-type%3Ajwt-bearer",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"access_token":"privacy-token","token_type":"Bearer","expires_in":300,"scope":"__ferroehr.ehr_existence"}"#,
            "application/json",
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(CHECK))
        .and(header("authorization", "Bearer privacy-token"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(r#"{{"ehrs":[{{"ehr_id":"{EHR}","status":"exists"}}]}}"#),
            "application/json",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let pem = rcgen::KeyPair::generate().unwrap().serialize_pem();
    let key = AssertionKey::from_pem(pem.as_bytes(), None, None).unwrap();
    let endpoint = Endpoint::Token(url::Url::parse(&format!("{}/token", server.uri())).unwrap());
    let mut grant =
        ClientCredentials::with_private_key_jwt(endpoint, "ferrotask-privacy".to_owned(), key);
    grant.scope = Some(ScopeSet::parse("__ferroehr.ehr_existence").unwrap());
    let moving = Moving::default();
    moving.set(Some(&format!("{}/openehr/v1", server.uri())));
    let cdr = ItsRestCdr::new(
        &config(),
        moving.location(),
        ServiceToken::new(grant).unwrap(),
    )
    .unwrap();
    let answer = cdr.ehr_existence(&[EhrId::new(EHR)]).await.unwrap();
    assert_eq!(answer, ExistenceAnswer::Answered(vec![Existence::Exists]));
}
