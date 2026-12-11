// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every refusal, failure and timeout is a typed error with the upstream
//! status, the refusal class and the request id, never an empty result, and
//! no error body reaches what the error renders.

use std::error::Error as _;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::error::{CdrError, Operation, Refusal};
use ferrotask_engine::cdr::{
    CdrPort, Commit, CommitVersion, EhrId, Query, QueryRequest, StoredQuery, Subject, TemplateId,
    VersionUid,
};
use http::StatusCode;
use openehr_its::rest::client::{Credentials, CredentialsError, CredentialsProvider};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::support::{EHR, Moving, VERSION, adapter, config};

/// An error body naming the EHR and quoting a value, as a CDR may send.
fn leaky_body() -> String {
    format!(
        r#"{{"message":"ehr_not_found: {EHR} has no composition with systolic 187","validationErrors":["/content[0]/data: 187 mm[Hg] exceeds {EHR}"]}}"#
    )
}

/// Returns everything `error` renders: its display, its `Debug` and every
/// source in its chain.
fn rendered(error: &CdrError) -> String {
    let mut text = format!("{error} {error:?}");
    let mut source = error.source();
    while let Some(cause) = source {
        write!(text, " {cause} {cause:?}").unwrap();
        source = cause.source();
    }
    text
}

fn assert_no_leak(error: &CdrError) {
    let text = rendered(error);
    assert!(!text.contains(EHR), "the EHR id leaks: {text}");
    for quoted in ["systolic", "mm[Hg]", "ehr_not_found"] {
        assert!(!text.contains(quoted), "the body leaks {quoted}: {text}");
    }
}

/// The request id the CDR received on its last request.
async fn received_request_id(server: &MockServer) -> String {
    let received = server.received_requests().await.unwrap();
    received
        .last()
        .unwrap()
        .headers
        .get("x-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned()
}

fn deletion() -> Commit {
    Commit {
        versions: vec![CommitVersion::Delete {
            preceding: VersionUid::new(VERSION),
        }],
        committer: serde_json::from_str(r#"{"_type":"PARTY_SELF"}"#).unwrap(),
        description: None,
    }
}

#[tokio::test]
async fn each_refusal_is_typed_with_its_status_class_and_request_id() {
    let cases = [
        (400, Refusal::Malformed),
        (401, Refusal::Unauthorized),
        (403, Refusal::Forbidden),
        (404, Refusal::NotFound),
        (406, Refusal::NotAcceptable),
        (418, Refusal::Undocumented),
    ];
    for (status, class) in cases {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/openehr/v1/definition/template/adl1.4/t1"))
            .respond_with(ResponseTemplate::new(status).set_body_string(leaky_body()))
            .mount(&server)
            .await;
        let error = adapter(&server.uri())
            .template(&TemplateId::Adl14("t1".to_owned()))
            .await
            .unwrap_err();
        assert_eq!(Some(StatusCode::from_u16(status).unwrap()), error.status());
        assert_eq!(Some(class), error.class(), "{status}");
        assert!(matches!(
            error,
            CdrError::Refused {
                operation: Operation::FetchTemplate,
                ..
            }
        ));
        assert_eq!(
            received_request_id(&server).await,
            error.request_id().unwrap().as_str(),
            "the request id is the one sent"
        );
        assert_no_leak(&error);
    }
}

#[tokio::test]
async fn a_commit_refusal_reads_the_body_only_for_its_class() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/openehr/v1/ehr/{EHR}/contribution")))
        .respond_with(ResponseTemplate::new(400).set_body_string(leaky_body()))
        .mount(&server)
        .await;
    let error = adapter(&server.uri())
        .commit(&EhrId::new(EHR), &deletion())
        .await
        .unwrap_err();
    assert_eq!(
        Some(Refusal::Invalid),
        error.class(),
        "a body listing validation errors"
    );
    assert_no_leak(&error);
    assert_eq!(
        received_request_id(&server).await,
        error.request_id().unwrap().as_str()
    );
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/openehr/v1/ehr/{EHR}/contribution")))
        .respond_with(ResponseTemplate::new(400).set_body_string(r#"{"message":"bad json"}"#))
        .mount(&server)
        .await;
    let error = adapter(&server.uri())
        .commit(&EhrId::new(EHR), &deletion())
        .await
        .unwrap_err();
    assert_eq!(
        Some(Refusal::Malformed),
        error.class(),
        "no validation errors"
    );
}

#[tokio::test]
async fn a_conflict_and_an_unknown_ehr_on_commit_are_typed() {
    for (status, class) in [(409, Refusal::Conflict), (404, Refusal::NotFound)] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!("/openehr/v1/ehr/{EHR}/contribution")))
            .respond_with(ResponseTemplate::new(status).set_body_string(leaky_body()))
            .mount(&server)
            .await;
        let error = adapter(&server.uri())
            .commit(&EhrId::new(EHR), &deletion())
            .await
            .unwrap_err();
        assert_eq!(Some(class), error.class(), "{status}");
        assert_no_leak(&error);
    }
}

#[tokio::test]
async fn a_query_refusal_or_timeout_is_never_an_empty_result() {
    let cases = [
        (400, Refusal::Malformed),
        (408, Refusal::QueryTimeout),
        (409, Refusal::Undocumented),
    ];
    for (status, class) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/openehr/v1/query/eu.ferrotask::systolic/1.0.0"))
            .respond_with(ResponseTemplate::new(status).set_body_string(leaky_body()))
            .mount(&server)
            .await;
        let mut request = QueryRequest::new(Query::new("eu.ferrotask::systolic", "1.0.0"));
        request.ehr = Some(EhrId::new(EHR));
        let error = adapter(&server.uri()).query(&request).await.unwrap_err();
        assert_eq!(Some(class), error.class(), "{status}");
        assert_no_leak(&error);
    }
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/openehr/v1/query/eu.ferrotask::missing/1.0.0"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let error = adapter(&server.uri())
        .query(&QueryRequest::new(Query::new(
            "eu.ferrotask::missing",
            "1.0.0",
        )))
        .await
        .unwrap_err();
    assert_eq!(
        Some(Refusal::NotFound),
        error.class(),
        "an unknown stored query is a refusal, never no data"
    );
}

#[tokio::test]
async fn an_unqualified_stored_query_name_or_version_is_refused_before_sending() {
    let server = MockServer::start().await;
    for query in [
        Query::new("not qualified", "1.0.0"),
        Query::new("eu.ferrotask::systolic", "one"),
    ] {
        let error = adapter(&server.uri())
            .query(&QueryRequest::new(query.clone()))
            .await
            .unwrap_err();
        assert!(matches!(error, CdrError::Request { .. }), "{error:?}");
        let error = adapter(&server.uri())
            .register_query(&StoredQuery::new(query, "SELECT e FROM EHR e"))
            .await
            .unwrap_err();
        assert!(matches!(error, CdrError::Request { .. }), "{error:?}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_refused_registration_is_typed_and_keeps_no_body() {
    let cases = [(400, Refusal::Malformed), (404, Refusal::Undocumented)];
    for (status, class) in cases {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(
                "/openehr/v1/definition/query/eu.ferrotask::systolic/1.0.0",
            ))
            .respond_with(ResponseTemplate::new(status).set_body_string(leaky_body()))
            .mount(&server)
            .await;
        let error = adapter(&server.uri())
            .register_query(&StoredQuery::new(
                Query::new("eu.ferrotask::systolic", "1.0.0"),
                "SELECT e FROM EHR e",
            ))
            .await
            .unwrap_err();
        assert_eq!(Some(class), error.class(), "{status}");
        assert_eq!(Some(StatusCode::from_u16(status).unwrap()), error.status());
        assert_no_leak(&error);
    }
}

#[tokio::test]
async fn a_server_failure_is_typed_with_its_status() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(ResponseTemplate::new(503).set_body_string(leaky_body()))
        .mount(&server)
        .await;
    let error = adapter(&server.uri())
        .ehr_of(&Subject::new("synthetic-subject-1", "ferrotask.test"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            CdrError::Failed {
                operation: Operation::ResolveEhr,
                status: StatusCode::SERVICE_UNAVAILABLE,
                ..
            }
        ),
        "{error:?}"
    );
    assert_no_leak(&error);
}

#[tokio::test]
async fn a_timeout_is_a_typed_error_naming_no_url() {
    // A listener that accepts and never answers, so the attempt runs out.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let held = tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            open.push(stream);
        }
    });
    let moving = Moving::default();
    moving.set(Some(&format!("http://{address}/openehr/v1")));
    let cdr = ItsRestCdr::new(
        &config().with_timeout(Duration::from_millis(200)),
        moving.location(),
        Credentials::bearer("t"),
    )
    .unwrap();
    let error = cdr
        .composition(&EhrId::new(EHR), &VersionUid::new(VERSION))
        .await
        .unwrap_err();
    held.abort();
    assert!(
        matches!(
            error,
            CdrError::Timeout {
                operation: Operation::ReadComposition,
                ..
            }
        ),
        "{error:?}"
    );
    assert_no_leak(&error);
}

#[tokio::test]
async fn an_unreachable_cdr_is_a_typed_error_naming_no_url() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let moving = Moving::default();
    moving.set(Some(&format!("http://{address}/openehr/v1")));
    let cdr = ItsRestCdr::new(&config(), moving.location(), Credentials::bearer("t")).unwrap();
    let error = cdr
        .composition(&EhrId::new(EHR), &VersionUid::new(VERSION))
        .await
        .unwrap_err();
    assert!(matches!(error, CdrError::Unreachable { .. }), "{error:?}");
    assert_no_leak(&error);
}

/// An identity that hands out a new token after each refusal and counts
/// the refusals.
#[derive(Debug, Default)]
struct Renewing {
    refusals: AtomicUsize,
}

#[async_trait::async_trait]
impl CredentialsProvider for Renewing {
    async fn credentials(&self) -> Result<Credentials, CredentialsError> {
        Ok(Credentials::bearer(format!(
            "token-{}",
            self.refusals.load(Ordering::SeqCst)
        )))
    }

    fn refused(&self) {
        self.refusals.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn a_refused_credential_is_renewed_once() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(|request: &Request| {
            let token = request
                .headers
                .get("authorization")
                .unwrap()
                .to_str()
                .unwrap();
            if token == "Bearer token-1" {
                ResponseTemplate::new(404)
            } else {
                ResponseTemplate::new(401)
            }
        })
        .mount(&server)
        .await;
    let identity = Arc::new(Renewing::default());
    let moving = Moving::default();
    moving.set(Some(&format!("{}/openehr/v1", server.uri())));
    let cdr = ItsRestCdr::new(&config(), moving.location(), Arc::clone(&identity)).unwrap();
    let subject = Subject::new("synthetic-subject-1", "ferrotask.test");
    assert_eq!(
        None,
        cdr.ehr_of(&subject).await.unwrap(),
        "the renewed token is accepted"
    );
    assert_eq!(1, identity.refusals.load(Ordering::SeqCst));
    let refused_twice = cdr
        .acting_for(Credentials::bearer("stale"))
        .ehr_of(&subject)
        .await
        .unwrap_err();
    assert_eq!(Some(Refusal::Unauthorized), refused_twice.class());
    assert_eq!(
        4,
        server.received_requests().await.unwrap().len(),
        "two for the renewal, two for the stale token, never a loop"
    );
}

#[tokio::test]
async fn a_401_below_the_assurance_minimum_is_cdr_assurance_refused() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(ResponseTemplate::new(401).insert_header(
            "www-authenticate",
            r#"Bearer realm="ferroehr", error="insufficient_user_authentication", acr_values="loa-high""#,
        ))
        .mount(&server)
        .await;
    let refused = adapter(&server.uri())
        .ehr_of(&Subject::new("synthetic-subject-1", "ferrotask.test"))
        .await
        .unwrap_err();
    assert!(refused.assurance_refused(), "{refused:?}");
    assert_eq!(Some(StatusCode::UNAUTHORIZED), refused.status());
    assert!(refused.request_id().is_some(), "the request id is kept");
    assert!(refused.to_string().contains("cdr_assurance_refused"));
    let plain = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("www-authenticate", r#"Bearer error="invalid_token""#),
        )
        .mount(&plain)
        .await;
    let refused = adapter(&plain.uri())
        .ehr_of(&Subject::new("synthetic-subject-1", "ferrotask.test"))
        .await
        .unwrap_err();
    assert_eq!(Some(Refusal::Unauthorized), refused.class());
}
