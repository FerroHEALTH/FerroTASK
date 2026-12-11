// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDR's declaration that it binds a system caller by every restriction
//! is read from its SMART discovery document (`docs/architecture.md`
//! section 11.3).

use ferrotask_cdr::capability::RESTRICTION_BINDS_SYSTEM;
use ferrotask_cdr::error::Operation;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::adapter;

const DISCOVERY: &str = "/.well-known/smart-configuration";

async fn answering(response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(DISCOVERY))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

fn document(capabilities: &[&str]) -> ResponseTemplate {
    let list = capabilities
        .iter()
        .map(|capability| format!("\"{capability}\""))
        .collect::<Vec<_>>()
        .join(",");
    ResponseTemplate::new(200).set_body_raw(
        format!(
            r#"{{"issuer":"https://as.test","token_endpoint":"https://as.test/token","capabilities":[{list}]}}"#
        ),
        "application/json",
    )
}

#[tokio::test]
async fn a_cdr_declaring_the_capability_binds_a_system_caller() {
    let server = answering(document(&["permission-v2", RESTRICTION_BINDS_SYSTEM])).await;
    assert!(adapter(&server.uri()).binds_system_caller().await.unwrap());
}

#[tokio::test]
async fn a_document_without_it_or_no_document_declares_nothing() {
    let without = answering(document(&["permission-v2"])).await;
    assert!(!adapter(&without.uri()).binds_system_caller().await.unwrap());
    let none = answering(ResponseTemplate::new(404)).await;
    assert!(!adapter(&none.uri()).binds_system_caller().await.unwrap());
}

#[tokio::test]
async fn a_failed_read_leaves_the_declaration_unknown() {
    let failing = answering(ResponseTemplate::new(503)).await;
    let error = adapter(&failing.uri())
        .binds_system_caller()
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains(&Operation::Discovery.to_string())
    );
    let unread = answering(ResponseTemplate::new(200).set_body_raw("<html/>", "text/html")).await;
    assert!(adapter(&unread.uri()).binds_system_caller().await.is_err());
}

#[tokio::test]
async fn the_document_is_read_below_a_rest_root_with_a_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/ferroehr/rest{DISCOVERY}")))
        .respond_with(document(&[RESTRICTION_BINDS_SYSTEM]))
        .mount(&server)
        .await;
    let moving = crate::support::Moving::default();
    moving.set(Some(&format!("{}/ferroehr/rest/openehr/v1", server.uri())));
    let cdr = ferrotask_cdr::adapter::ItsRestCdr::new(
        &crate::support::config(),
        moving.location(),
        openehr_its::rest::client::Credentials::bearer("t"),
    )
    .unwrap();
    assert!(cdr.binds_system_caller().await.unwrap());
    let asked: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| request.url.path().to_owned())
        .collect();
    assert_eq!(asked, [format!("/ferroehr/rest{DISCOVERY}")]);
}
