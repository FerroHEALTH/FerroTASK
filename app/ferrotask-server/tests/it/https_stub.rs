// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An `https` peer on the loopback for the outbound lanes' cases, served by
//! `ferrohealth-server` under a fresh rcgen certificate for `localhost`:
//! `POST /token` answers an RFC 6749 §5.1 bearer token, and every other
//! `POST` is recorded with its `Authorization` header and answered `204`,
//! or `503` while refusals are left.

#![expect(
    clippy::disallowed_types,
    reason = "a recorded body is JSON on the wire"
)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;

use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::post;
use ferrohealth_server::section::ServerSection;
use serde_json::{Value, json};
use tempfile::NamedTempFile;

/// The access token `POST /token` answers.
pub(crate) const TOKEN: &str = "t-1";

/// One request the peer recorded.
#[derive(Debug, Clone)]
pub(crate) struct Posted {
    /// Its path.
    pub(crate) path: String,
    /// Its `Authorization` header.
    pub(crate) authorization: Option<String>,
    /// Its body.
    pub(crate) body: Value,
}

/// The peer, served until it is dropped.
pub(crate) struct Peer {
    /// Its base URL, `https://localhost:<port>`.
    pub(crate) base: String,
    /// The client TLS that trusts its certificate.
    pub(crate) tls: rustls::ClientConfig,
    posted: Arc<Mutex<Vec<Posted>>>,
    refusals: Arc<AtomicUsize>,
    roots: NamedTempFile,
    _files: (NamedTempFile, NamedTempFile),
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Peer {
    /// Every request recorded so far, in order.
    pub(crate) fn posted(&self) -> Vec<Posted> {
        self.posted.lock().unwrap().clone()
    }

    /// The PEM file of the root that verifies the peer.
    pub(crate) fn roots_file(&self) -> &std::path::Path {
        self.roots.path()
    }

    /// Refuses the next `count` recorded requests with `503`.
    pub(crate) fn refuse(&self, count: usize) {
        self.refusals.store(count, Ordering::SeqCst);
    }
}

/// Starts a peer that refuses its first `refusals` recorded requests.
pub(crate) async fn start(refusals: usize) -> Peer {
    let minted = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let certificate = NamedTempFile::new().unwrap();
    std::fs::write(certificate.path(), minted.cert.pem()).unwrap();
    let key = NamedTempFile::new().unwrap();
    std::fs::write(key.path(), minted.signing_key.serialize_pem()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let section: ServerSection = serde_json::from_value(json!({
        "listen": format!("127.0.0.1:{port}"),
        "tls": {"certificate_file": certificate.path(), "key_file": key.path()}
    }))
    .unwrap();
    let posted = Arc::new(Mutex::new(Vec::new()));
    let left = Arc::new(AtomicUsize::new(refusals));
    let (seen, refusing) = (Arc::clone(&posted), Arc::clone(&left));
    let record = move |uri: Uri, headers: HeaderMap, body: axum::body::Bytes| {
        let (seen, refusing) = (Arc::clone(&seen), Arc::clone(&refusing));
        async move {
            seen.lock().unwrap().push(Posted {
                path: uri.path().to_owned(),
                authorization: headers
                    .get(http::header::AUTHORIZATION)
                    .map(|value| value.to_str().unwrap().to_owned()),
                body: serde_json::from_slice(&body).unwrap_or(Value::Null),
            });
            let refused = refusing
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok();
            if refused {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::NO_CONTENT
            }
        }
    };
    let app = Router::new()
        .route(
            "/token",
            post(|| async {
                axum::Json(
                    json!({"access_token": TOKEN, "token_type": "Bearer", "expires_in": 300}),
                )
                .into_response()
            }),
        )
        .fallback(post(record));
    let server = tokio::spawn(async move {
        let _served = ferrohealth_server::serve::run(
            listener,
            app,
            &section,
            ferrohealth_health::lifecycle::Lifecycle::default(),
            std::future::pending(),
        )
        .await;
    });
    let roots_file = NamedTempFile::new().unwrap();
    std::fs::write(roots_file.path(), minted.cert.pem()).unwrap();
    let mut trusted = rustls::RootCertStore::empty();
    trusted.add(minted.cert.der().clone()).unwrap();
    Peer {
        base: format!("https://localhost:{port}"),
        tls: ferrotask_cdr::adapter::client_tls(trusted).unwrap(),
        posted,
        refusals: left,
        roots: roots_file,
        _files: (certificate, key),
        server,
    }
}
