// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The base URL is read on every call: a changed `cdr` setting applies to
//! the next call with no restart, and an unset one reaches no CDR.

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::cdr::{CdrPort, Subject};
use openehr_its::rest::client::Credentials;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::{Moving, config};

async fn cdr_answering_404() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/openehr/v1/ehr"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn a_changed_base_url_is_used_by_the_next_call() {
    let first = cdr_answering_404().await;
    let second = cdr_answering_404().await;
    let moving = Moving::default();
    moving.set(Some(&format!("{}/openehr/v1", first.uri())));
    let cdr = ItsRestCdr::new(&config(), moving.location(), Credentials::bearer("t")).unwrap();
    let subject = Subject::new("synthetic-subject-1", "ferrotask.test");
    cdr.ehr_of(&subject).await.unwrap();
    moving.set(Some(&format!("{}/openehr/v1", second.uri())));
    cdr.ehr_of(&subject).await.unwrap();
    assert_eq!(
        1,
        first.received_requests().await.unwrap().len(),
        "the first call"
    );
    assert_eq!(
        1,
        second.received_requests().await.unwrap().len(),
        "the next call goes to the new URL"
    );
}

#[tokio::test]
async fn an_unset_base_url_reaches_no_cdr() {
    let moving = Moving::default();
    let cdr = ItsRestCdr::new(&config(), moving.location(), Credentials::bearer("t")).unwrap();
    let error = cdr
        .ehr_of(&Subject::new("synthetic-subject-1", "ferrotask.test"))
        .await
        .unwrap_err();
    assert!(matches!(error, CdrError::Unset), "{error:?}");
    assert_eq!("no CDR base URL is set", error.to_string());
}
