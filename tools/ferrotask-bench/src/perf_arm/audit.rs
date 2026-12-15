// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Where the arm's access records go: an audit record repository that
//! takes every record, and a sink that keeps none.

use ehds_logging::record::AccessRecord;
use ehds_logging::sink::{AccessSink, Reservation, SinkError};

use super::ArmError;

/// An audit record repository that takes every record, over plain HTTP on
/// loopback, so the server's audit spool drains as it would in production
/// and never fills; returns its origin.
pub(super) async fn repository() -> Result<String, ArmError> {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://127.0.0.1:{}", tcp.local_addr()?.port());
    let app = axum::Router::new()
        .route("/fhir", axum::routing::post(take_batch))
        .route(
            "/fhir/AuditEvent",
            axum::routing::post(|| async { axum::http::StatusCode::CREATED }),
        );
    tokio::spawn(async move { axum::serve(tcp, app).await });
    Ok(origin)
}

/// Answers a `batch` Bundle of `AuditEvent`s with a `batch-response`
/// holding one `201 Created` entry per record (IHE ITI TF-2 §3.20.4.5.2).
async fn take_batch(body: String) -> ([(axum::http::HeaderName, &'static str); 1], String) {
    // NOTE: no specification governs this: our own design; the feed writes each entry's request as this text, so counting it counts the records.
    let records = body
        .matches(r#""request":{"method":"POST","url":"AuditEvent"}"#)
        .count();
    let entries = vec![r#"{"response":{"status":"201 Created"}}"#; records].join(",");
    (
        [(axum::http::header::CONTENT_TYPE, "application/fhir+json")],
        format!(r#"{{"resourceType":"Bundle","type":"batch-response","entry":[{entries}]}}"#),
    )
}

/// An access record sink that keeps nothing: the gate measures the server,
/// and the records of the settings it seeds are no part of that.
#[derive(Debug)]
pub(super) struct Discard;

#[derive(Debug)]
struct Discarded;

#[async_trait::async_trait]
impl Reservation for Discarded {
    async fn store(self: Box<Self>, _record: AccessRecord) -> Result<(), SinkError> {
        Ok(())
    }
}

#[async_trait::async_trait]
impl AccessSink for Discard {
    async fn store(&self, _record: AccessRecord) -> Result<(), SinkError> {
        Ok(())
    }

    async fn reserve(&self) -> Result<Box<dyn Reservation>, SinkError> {
        Ok(Box::new(Discarded))
    }
}
