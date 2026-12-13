// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A REST API refusal served through the family stack names the server's
//! request id as its problem's `instance` (RFC 9457 §3.1.5).

use axum::routing::get;
use ferrohealth_health::lifecycle::Lifecycle;
use ferrohealth_health::registry::Registry;
use ferrohealth_server::health::Health;
use ferrohealth_server::section::ServerSection;
use ferrohealth_server::stack::{self, StackPolicy};
use ferrotask_server::api::error::{ApiError, proc};

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    reason = "the problem is read as JSON, the wire seam it is answered at"
)]
async fn a_refusal_names_the_request_id_as_its_instance() {
    let lifecycle = Lifecycle::default();
    lifecycle.booted();
    let app = stack::app(
        axum::Router::new().route(
            "/refused",
            get(|| async { ApiError::new(proc::STATE, "no such move") }),
        ),
        Health::new(Registry::default(), lifecycle),
        &ServerSection::default(),
        StackPolicy::default(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let response = reqwest::get(format!("http://{address}/refused"))
        .await
        .unwrap();
    let id = response.headers()["x-request-id"]
        .to_str()
        .unwrap()
        .to_owned();
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(
        serde_json::json!(format!("urn:uuid:{id}")),
        body["instance"],
        "{body}"
    );
    assert_eq!("P-STATE", body["codes"][0]["code"]);
}
