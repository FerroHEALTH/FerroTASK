// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A worklist query whose probe of the caller's EHRs the CDR fails answers
//! `P-CDR` with the CDR's status, refusal class and request id, the answer
//! `GET /worklist` gives. The CDR is a stub.

#![expect(
    clippy::disallowed_types,
    reason = "the problem is read as JSON, the wire seam it is answered at"
)]

use std::collections::BTreeSet;

use axum::response::IntoResponse;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_server::api::error::ApiError;
use ferrotask_server::worklist::reads::{CdrReadable, ReadAnswers, Readable};
use ferrotask_server::worklist::{RecheckFailed, WorklistError};
use http::StatusCode;
use openehr_its::rest::client::Credentials;
use serde_json::Value;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::cdr::one_try_config;

/// The invented EHR every case probes.
const EHR: &str = "7d44b88c-4199-4bad-97dc-d78268e01398";

/// The answer `GET /worklist` gives when the CDR answers the probe of
/// [`EHR`] with `status`, and the request id FerroTASK sent.
async fn probed(status: u16) -> (StatusCode, Value, String) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/openehr/v1/ehr/{EHR}")))
        .respond_with(ResponseTemplate::new(status))
        .mount(&server)
        .await;
    let url = url::Url::parse(&format!("{}/openehr/v1", server.uri())).unwrap();
    let cdr = ItsRestCdr::new(
        &one_try_config(),
        move || Some(url.clone()),
        Credentials::bearer("invented-token"),
    )
    .unwrap();
    let answers = ReadAnswers::default();
    let probe = CdrReadable {
        cdr: &cdr,
        answers: &answers,
        subject: "clinician-7",
    }
    .reads(BTreeSet::from([EHR.to_owned()]))
    .await
    .unwrap_err();
    let failed: WorklistError<RecheckFailed> = WorklistError::Probe(Box::new(probe));
    let response = ApiError::failure(&failed).into_response();
    let answered = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let sent = server.received_requests().await.unwrap();
    let request_id = sent
        .first()
        .and_then(|request| request.headers.get("x-request-id"))
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    (
        answered,
        serde_json::from_slice(&bytes).unwrap(),
        request_id,
    )
}

#[tokio::test]
async fn a_probe_the_cdr_refuses_answers_p_cdr_with_its_status_class_and_request_id() {
    let (status, body, request_id) = probed(403).await;
    assert_eq!(StatusCode::BAD_GATEWAY, status);
    assert_eq!("P-CDR", body["codes"][0]["code"], "{body}");
    assert_eq!(403, body["upstream_status"], "{body}");
    assert_eq!("Forbidden", body["refusal_class"], "{body}");
    assert_eq!(request_id, body["cdr_request_id"], "{body}");
}

#[tokio::test]
async fn a_probe_the_cdr_fails_answers_p_cdr_with_its_status_and_request_id() {
    let (status, body, request_id) = probed(503).await;
    assert_eq!(StatusCode::BAD_GATEWAY, status);
    assert_eq!("P-CDR", body["codes"][0]["code"], "{body}");
    assert_eq!(503, body["upstream_status"], "{body}");
    assert!(body.get("refusal_class").is_none(), "{body}");
    assert_eq!(request_id, body["cdr_request_id"], "{body}");
}
