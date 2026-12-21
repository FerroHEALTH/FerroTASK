// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The TLS 1.3 key exchange of docs/architecture.md section 26.3: every
//! client of the server takes the aws-lc-rs provider with X25519MLKEM768
//! (RFC 10024) first, and the store's PostgreSQL, set to offer the hybrid
//! group, agrees on it with that provider and on X25519 with a
//! classical-only client.
//!
//! The listener agrees on X25519MLKEM768 with a client that offers it and
//! on X25519 with a client that offers only X25519. The terminology client,
//! the OTLP export and the object-lock sink offer X25519MLKEM768, X25519,
//! P-256 and P-384 in that order, and agree on X25519MLKEM768 with a peer
//! that offers it and on P-384 with a classical rustls peer, which picks by
//! its own rank from 0.23.49 on (RFC 8446 section 4.2.7). The test peer and
//! probe are the family's, `ferrohealth_server::test_peer`. The peer's certificate
//! is trusted by no root, so each client's call ends after the key exchange,
//! which the peer has recorded by then.

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use ferrohealth_server::test_peer::{KxPeer, kx_probe};
use ferrotask_cds::evaluate::terminology::{Coding, Function, Question, TerminologyServer as _};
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
    // NOTE: sqlx 0.9 builds its client from aws_lc_rs::default_provider(); reqwest
    // 0.13 takes the process default `ferrotask_server::RUN` installs.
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

/// The groups every client offers, in the order of
/// `ferrohealth_server::tls::provider`.
const FAMILY_OFFER: [NamedGroup; 4] = [
    NamedGroup::X25519MLKEM768,
    NamedGroup::X25519,
    NamedGroup::secp256r1,
    NamedGroup::secp384r1,
];

/// A peer that offers the hybrid group after X25519, so the client's
/// preference decides, and a classical-only one that offers P-384, X25519
/// and P-256, which a rustls 0.23.49 peer answers with P-384, each with the
/// group the client agrees on.
fn peers() -> [(KxPeer, NamedGroup); 2] {
    [
        (
            KxPeer::start(vec![
                aws_lc_rs::kx_group::X25519,
                aws_lc_rs::kx_group::X25519MLKEM768,
            ])
            .unwrap(),
            NamedGroup::X25519MLKEM768,
        ),
        (
            KxPeer::start(vec![
                aws_lc_rs::kx_group::SECP384R1,
                aws_lc_rs::kx_group::X25519,
                aws_lc_rs::kx_group::SECP256R1,
            ])
            .unwrap(),
            NamedGroup::secp384r1,
        ),
    ]
}

#[test]
fn the_listener_agrees_on_x25519mlkem768_and_still_on_x25519() {
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let certificate = crate::support::file(&generated.cert.pem());
    let key = crate::support::file(&generated.signing_key.serialize_pem());
    let address = crate::support::free_address();
    let journal = crate::support::Journal::new();
    let config = crate::support::file(&format!(
        "profile = \"development\"\n\
         [server]\nlisten = \"{address}\"\nshutdown_timeout = \"5s\"\n\
         [server.tls]\ncertificate_file = {:?}\nkey_file = {:?}\n\
         [store]\nurl = \"postgres://app:pw@localhost:1/ferrotask?sslmode=verify-full\"\n\
         [keys]\n{}{}",
        certificate.path().display().to_string(),
        key.path().display().to_string(),
        journal.key_line(),
        journal.sink_table(),
    ));
    let server = crate::support::serve(config.path(), address);
    let mut roots = RootCertStore::empty();
    roots.add(generated.cert.der().clone()).unwrap();
    let roots = Arc::new(roots);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for (offered, expected) in [
        (
            vec![
                aws_lc_rs::kx_group::X25519MLKEM768,
                aws_lc_rs::kx_group::X25519,
            ],
            NamedGroup::X25519MLKEM768,
        ),
        (vec![aws_lc_rs::kx_group::X25519], NamedGroup::X25519),
    ] {
        let name = ServerName::try_from("localhost").unwrap();
        let agreed = runtime.block_on(kx_probe(address, name, Arc::clone(&roots), offered));
        assert_eq!(expected, agreed.unwrap());
    }
    let status = crate::support::terminate(server, Duration::from_secs(10));
    assert!(status.success(), "a drained stop exits 0: {status:?}");
}

/// A binary with no argument of its own, so a case builds its clients inside
/// [`ferrotask_server::RUN`], over the process default it installs.
#[derive(Debug, clap::Parser)]
struct Cli {}

/// Runs `job` on the run path of the binary and asserts it succeeds.
fn on_the_run_path<F: Future<Output = ()>>(job: F) {
    let code = ferrotask_server::RUN.run(["ferrotask"], |_: Cli| async {
        job.await;
        Ok(std::process::ExitCode::SUCCESS)
    });
    assert_eq!(std::process::ExitCode::SUCCESS, code);
}

#[test]
fn the_terminology_client_prefers_x25519mlkem768_and_falls_back_to_a_classical_group() {
    on_the_run_path(the_terminology_client_cases());
}

/// The terminology client against each of [`peers`].
async fn the_terminology_client_cases() {
    use ferrobridge_term::client::Client;
    use ferrobridge_term::config::{Config, RetryPolicy, WireVersion};
    for (peer, expected) in peers() {
        let base = url::Url::parse(&format!("{}fhir", peer.url())).unwrap();
        let config = Config::new(base, WireVersion::R4)
            .with_timeout(Duration::from_secs(5))
            .with_retry(RetryPolicy {
                max_attempts: 1,
                initial_backoff: Duration::from_millis(1),
                max_backoff: Duration::from_millis(1),
            });
        let adapter =
            ferrotask_server::terminology::ServerTerminology::new(Client::new(config).unwrap());
        let coding = |code: &str| Coding {
            reference: "sct".to_owned(),
            system: "http://snomed.info/sct".to_owned(),
            version: None,
            code: code.to_owned(),
        };
        let answer = adapter
            .ask(&Question {
                function: Function::Subsumes,
                code_a: coding("372862008"),
                code_b: Some(coding("372756006")),
                value_set: None,
            })
            .await;
        assert!(
            answer.is_err(),
            "the peer's certificate is trusted by no root"
        );
        assert_eq!(FAMILY_OFFER.to_vec(), peer.offered(0).unwrap());
        assert_eq!(Some(expected), peer.first().unwrap());
    }
}

#[test]
fn the_object_lock_sink_prefers_x25519mlkem768_and_falls_back_to_a_classical_group() {
    on_the_run_path(the_object_lock_sink_cases());
}

/// The object-lock sink against each of [`peers`].
async fn the_object_lock_sink_cases() {
    use ferrohealth_config::tls::TlsClientSection;
    use ferrohealth_secret::secret::Secret;
    use ferrohealth_smart::config::{ServerTls, TlsBuilder as _};
    use ferrotask_store::sink::object_lock::{ObjectLockConfig, ObjectLockSink};
    for (peer, expected) in peers() {
        let tls = ServerTls
            .build("journal.sink.tls", &TlsClientSection::default(), &[])
            .unwrap();
        let sink = ObjectLockSink::new(ObjectLockConfig {
            endpoint: peer.url().parse().unwrap(),
            bucket: "ferrotask-sink".to_owned(),
            prefix: "heads".to_owned(),
            region: "eu-west-1".to_owned(),
            access_key_id: "id".to_owned(),
            secret_access_key: Secret::new("secret"),
            tls: Arc::clone(tls.config()),
            keep: None,
        })
        .unwrap();
        assert!(
            sink.segments().await.is_err(),
            "the peer's certificate is trusted by no root"
        );
        assert_eq!(FAMILY_OFFER.to_vec(), peer.offered(0).unwrap());
        assert_eq!(Some(expected), peer.first().unwrap());
    }
}

// NOTE: ferrotask_server::telemetry installs what ferrohealth_server::telemetry::build
// returns; the build alone is taken, since a process holds one installed subscriber.
#[tokio::test(flavor = "multi_thread")]
async fn the_otlp_export_prefers_x25519mlkem768_and_falls_back_to_a_classical_group() {
    use ferrohealth_secret::secret_url::SecretUrl;
    use ferrohealth_telemetry::section::{OtlpSection, TelemetrySection};
    use ferrohealth_telemetry::telemetry::Service;
    for (peer, expected) in peers() {
        let section = TelemetrySection {
            otlp: Some(OtlpSection {
                endpoint: SecretUrl::new(format!("https://{}", peer.address())),
                ..OtlpSection::default()
            }),
            ..TelemetrySection::default()
        };
        let (telemetry, clearing) =
            ferrohealth_server::telemetry::build(&section, Service::new("ferrotask", "0.0.0"))
                .unwrap();
        assert!(clearing.is_none(), "no trust_roots_file, so no clearing");
        telemetry
            .meter("ferrotask_server")
            .u64_counter("ferrotask.post_quantum")
            .build()
            .add(1, &[]);
        let flushed = tokio::task::spawn_blocking(move || telemetry.shutdown())
            .await
            .unwrap();
        assert!(
            flushed.is_err(),
            "the peer's certificate is trusted by no root"
        );
        assert_eq!(FAMILY_OFFER.to_vec(), peer.offered(0).unwrap());
        assert_eq!(Some(expected), peer.first().unwrap());
    }
}
