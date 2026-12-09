// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The TLS 1.3 key exchange of docs/architecture.md section 26.3: every
//! client of the server takes the aws-lc-rs provider with X25519MLKEM768
//! (RFC 10024) first, and the store's PostgreSQL, set to offer the hybrid
//! group, agrees on it with that provider and on X25519 with a
//! classical-only client.

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::sync::Arc;

use ferrotask_testkit::containers::{E2E_GATE, E2E_GATE_VALUE, e2e_enabled, postgres};
use rustls::crypto::{CryptoProvider, SupportedKxGroup, aws_lc_rs};
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, NamedGroup, RootCertStore};

/// The `SSLRequest` of the PostgreSQL protocol: its length, 8, and the code
/// 80877103 (PostgreSQL 19 documentation, section 54.2.10).
const SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f];

/// The groups of `provider` by name, in its order.
fn groups(provider: &CryptoProvider) -> Vec<NamedGroup> {
    provider
        .kx_groups
        .iter()
        .map(|group| group.name())
        .collect()
}

#[test]
fn every_client_takes_the_aws_lc_rs_provider_with_x25519mlkem768_first() {
    // NOTE: sqlx 0.9 builds its client from aws_lc_rs::default_provider(), and
    // reqwest 0.13 (the terminology client) does when no default is installed.
    let default = groups(&aws_lc_rs::default_provider());
    assert_eq!(Some(&NamedGroup::X25519MLKEM768), default.first());
    assert!(default.contains(&NamedGroup::X25519), "{default:?}");
    if let Some(installed) = CryptoProvider::get_default() {
        assert_eq!(
            Some(&NamedGroup::X25519MLKEM768),
            groups(installed).first(),
            "an installed default provider keeps the hybrid group first"
        );
    }
    // NOTE: the listener and the OTLP export's TlsClient take this provider.
    assert_eq!(
        vec![
            NamedGroup::X25519MLKEM768,
            NamedGroup::X25519,
            NamedGroup::secp256r1,
            NamedGroup::secp384r1,
        ],
        groups(&ferrohealth_server::tls::provider())
    );
}

/// Opens a TLS 1.3 session with the PostgreSQL on `port`, verified under
/// `ca`, offering `offered` or, when `None`, the default provider's groups,
/// and returns the group the server agreed on.
fn agreed_group(
    port: u16,
    ca: &str,
    offered: Option<Vec<&'static dyn SupportedKxGroup>>,
) -> NamedGroup {
    let mut provider = aws_lc_rs::default_provider();
    if let Some(offered) = offered {
        provider.kx_groups = offered;
    }
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(ca.as_bytes()).unwrap())
        .unwrap();
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let mut stream = TcpStream::connect(("localhost", port)).unwrap();
    stream.write_all(&SSL_REQUEST).unwrap();
    let mut answer = [0_u8; 1];
    stream.read_exact(&mut answer).unwrap();
    assert_eq!(b'S', answer[0], "the server takes TLS");
    let mut connection =
        ClientConnection::new(Arc::new(config), ServerName::try_from("localhost").unwrap())
            .unwrap();
    while connection.is_handshaking() {
        connection.complete_io(&mut stream).unwrap();
    }
    connection.negotiated_key_exchange_group().unwrap().name()
}

#[tokio::test]
async fn the_store_connection_agrees_on_x25519mlkem768() {
    if !e2e_enabled() {
        eprintln!(
            "skipped the_store_connection_agrees_on_x25519mlkem768: set {E2E_GATE}={E2E_GATE_VALUE}"
        );
        return;
    }
    let postgres = postgres().await.unwrap();
    let port = postgres.port();
    let ca = postgres.ca().to_owned();
    let (hybrid, classical) = tokio::task::spawn_blocking(move || {
        (
            agreed_group(port, &ca, None),
            agreed_group(port, &ca, Some(vec![aws_lc_rs::kx_group::X25519])),
        )
    })
    .await
    .unwrap();
    assert_eq!(NamedGroup::X25519MLKEM768, hybrid);
    assert_eq!(NamedGroup::X25519, classical);
}
