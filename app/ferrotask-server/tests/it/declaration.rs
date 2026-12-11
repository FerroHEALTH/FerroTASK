// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A2b runs only against a CDR that declares it binds a system caller by
//! every restriction (`docs/architecture.md` section 11.3): the server
//! starts with A2b suspended, enables it once the declaration is read, and
//! turns A2b actions into proposals and says so when the declaration is
//! lost.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrohealth_health::document::State;
use ferrohealth_health::registry::Outcome;
use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrotask_cdr::adapter::{Config, client_tls};
use ferrotask_cdr::capability::RESTRICTION_BINDS_SYSTEM;
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_server::declaration::{CdrDeclaration, Declaration, outcome};
use openehr_its::rest::client::RetryPolicy;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A CDR whose discovery document declares `capabilities`, beside the token
/// endpoint of the service identity.
async fn cdr_declaring(capabilities: &[&str]) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"access_token":"service-token","token_type":"Bearer","expires_in":300}"#,
            "application/json",
        ))
        .mount(&server)
        .await;
    let list = capabilities
        .iter()
        .map(|capability| format!("\"{capability}\""))
        .collect::<Vec<_>>()
        .join(",");
    Mock::given(method("GET"))
        .and(path("/.well-known/smart-configuration"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(r#"{{"capabilities":[{list}]}}"#),
            "application/json",
        ))
        .mount(&server)
        .await;
    server
}

/// The service identity's adapter at whatever `at` points to.
fn service_cdr(at: &Arc<Mutex<String>>) -> ServiceCdr {
    let config = Config::new(client_tls(rustls::RootCertStore::empty()).unwrap())
        .with_timeout(Duration::from_secs(5))
        .with_retry(RetryPolicy {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        });
    let token_at = Arc::clone(at);
    let token = ServiceToken::new(ClientCredentials::new(
        Endpoint::Token(url::Url::parse(&format!("{}/token", token_at.lock().unwrap())).unwrap()),
        "ferrotask".to_owned(),
        "test-secret".to_owned().into(),
    ))
    .unwrap();
    let base = Arc::clone(at);
    ServiceCdr::new(
        &config,
        move || url::Url::parse(&format!("{}/openehr/v1", base.lock().unwrap())).ok(),
        token,
    )
    .unwrap()
}

#[tokio::test]
async fn a2b_starts_suspended_against_an_unreachable_cdr_and_enables_once_read() {
    let gone = MockServer::start().await;
    let at = Arc::new(Mutex::new(gone.uri()));
    drop(gone);
    let cdr = service_cdr(&at);
    let declaration = CdrDeclaration::default();
    assert_eq!(
        Declaration::Unread,
        declaration.state(),
        "start waits on nothing"
    );
    assert_eq!(Declaration::Unread, declaration.refresh(&cdr).await);
    assert!(!declaration.binds_system_caller(), "A2b stays suspended");
    assert_eq!(
        State::Degraded,
        outcome(true, declaration.state()).state(),
        "the health document says A2b is suspended"
    );
    let server = cdr_declaring(&[RESTRICTION_BINDS_SYSTEM]).await;
    let cdr = {
        *at.lock().unwrap() = server.uri();
        service_cdr(&at)
    };
    assert_eq!(Declaration::Declared, declaration.refresh(&cdr).await);
    assert!(
        declaration.binds_system_caller(),
        "A2b is enabled once read"
    );
    assert_eq!(Outcome::up(), outcome(true, declaration.state()));
}

#[tokio::test]
async fn a_lost_declaration_turns_a2b_into_proposals_and_says_why() {
    let server = cdr_declaring(&[RESTRICTION_BINDS_SYSTEM]).await;
    let at = Arc::new(Mutex::new(server.uri()));
    let cdr = service_cdr(&at);
    let declaration = CdrDeclaration::default();
    declaration.refresh(&cdr).await;
    assert!(declaration.binds_system_caller());
    let without = cdr_declaring(&["permission-v2"]).await;
    *at.lock().unwrap() = without.uri();
    assert_eq!(Declaration::Undeclared, declaration.refresh(&cdr).await);
    assert!(
        !declaration.binds_system_caller(),
        "every A2b check now proposes"
    );
    let reported = format!("{:?}", outcome(true, declaration.state()));
    assert!(reported.contains(RESTRICTION_BINDS_SYSTEM), "{reported}");
    assert!(reported.contains("A2a proposal"), "{reported}");
    assert_eq!(
        Outcome::up(),
        outcome(false, declaration.state()),
        "nothing to report while unattended_clinical is off"
    );
}
