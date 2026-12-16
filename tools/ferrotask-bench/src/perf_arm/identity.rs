// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The identities of the arm: its journal key, the person token the plan
//! sends, the authorization server's token endpoint and the reference CDR
//! the service identity reads.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ferrohealth_openpgp_pq::encoding::{Encoding, encode};
use ferrohealth_openpgp_pq::key::Key;
use ferrotask_server::config::keys::{JournalKey, journal_user_id};
use ferrotask_store::journal::SigningRole;
use ferrotask_testkit::containers::cdr;
use ferrotask_testkit::issuer::{AUDIENCE, ISSUER, TestIssuer};
use ferrotask_testkit::tls::TlsMaterial;

use super::{ACR, ArmError, CEILING, EHRS, SERVICE};

/// Writes the application's journal key and the three roles' certificates
/// into `dir`, and returns the key for the settings migration's lane.
pub(super) fn journal(dir: &Path) -> Result<JournalKey, ArmError> {
    let boxed = |error: ferrohealth_openpgp_pq::error::Error| ArmError::Journal(Box::new(error));
    let key =
        Key::generate(&[journal_user_id(SigningRole::Application).as_str()]).map_err(boxed)?;
    let mut certificates = vec![key.certificate().clone()];
    for role in [SigningRole::Privacy, SigningRole::Signer] {
        certificates.push(
            Key::generate(&[journal_user_id(role).as_str()])
                .map_err(boxed)?
                .certificate()
                .clone(),
        );
    }
    std::fs::write(
        dir.join("journal-key.asc"),
        encode(&[key.signed().clone()], Encoding::Armored).map_err(boxed)?,
    )?;
    std::fs::write(
        dir.join("journal-certificates.asc"),
        ferrohealth_openpgp_pq::certificate::encode_all(&certificates, Encoding::Armored)
            .map_err(boxed)?,
    )?;
    JournalKey::from_key(&key).map_err(|error| ArmError::Journal(Box::new(error)))
}

/// A token of `issuer` for a person who reads and moves the plan's
/// executions and tasks at the server on `port`, living `lifetime`.
pub(super) fn token(
    issuer: &TestIssuer,
    port: u16,
    lifetime: Duration,
) -> Result<String, ArmError> {
    let exp = jiff::Timestamp::now()
        .as_second()
        .saturating_add(i64::try_from(lifetime.as_secs()).unwrap_or(i64::MAX));
    issuer
        .person_token(
            "perf-nurse",
            "perf-client",
            "user/execution-*.cruds user/task-*.cruds",
            ACR,
            &[&format!("http://127.0.0.1:{port}")],
            exp,
        )
        .map_err(|error| ArmError::Token(Box::new(error)))
}

/// The authorization server's token endpoint: a bound token of the
/// service identity for its client credentials grant, and a person's token
/// for the CDR for a token exchange (RFC 8693 section 2.2).
struct Authority {
    issuer: Arc<TestIssuer>,
    thumbprint: String,
    /// The CDS client's JWK Set, served at `/jwks`.
    jwks: String,
}

/// A token endpoint's answer (RFC 6749 section 5.1; RFC 8693 section 2.2.1).
#[derive(serde::Serialize)]
struct TokenAnswer {
    access_token: String,
    token_type: &'static str,
    expires_in: u32,
    issued_token_type: &'static str,
}

async fn issue(
    axum::extract::State(authority): axum::extract::State<Arc<Authority>>,
    body: String,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    let issued = if body.contains("token-exchange") {
        let exp = jiff::Timestamp::now().as_second().saturating_add(600);
        authority.issuer.person_token(
            "perf-nurse",
            SERVICE,
            &CEILING.join(" "),
            ACR,
            &[AUDIENCE],
            exp,
        )
    } else {
        authority.issuer.bound_token(
            SERVICE,
            "__ferroehr.outbox",
            &["ADMIN"],
            &authority.thumbprint,
        )
    };
    match issued {
        Ok(access_token) => axum::Json(TokenAnswer {
            access_token,
            token_type: "Bearer",
            expires_in: 600,
            issued_token_type: "urn:ietf:params:oauth:token-type:access_token",
        })
        .into_response(),
        Err(_) => axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// The CDS client's JWK Set, the `jwks_uri` its `cds_clients` entry names.
async fn key_set(
    axum::extract::State(authority): axum::extract::State<Arc<Authority>>,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        authority.jwks.clone(),
    )
        .into_response()
}

/// Serves the token endpoint and the CDS client's key set `jwks` over TLS
/// under the CDR listener's server certificate, which names `127.0.0.1`, so
/// one root verifies both; returns its origin.
async fn authority(
    dir: &Path,
    issuer: &Arc<TestIssuer>,
    listener: &TlsMaterial,
    jwks: String,
) -> Result<String, ArmError> {
    let boxed = |error: Box<dyn std::error::Error + Send + Sync>| ArmError::Token(error);
    std::fs::write(dir.join("authority.pem"), listener.server_certificate())?;
    std::fs::write(dir.join("authority-key.pem"), listener.server_key())?;
    let section: ferrohealth_server::section::TlsSection = serde_json::from_str(&format!(
        r#"{{"certificate_file":{},"key_file":{}}}"#,
        serde_json::to_string(&dir.join("authority.pem"))?,
        serde_json::to_string(&dir.join("authority-key.pem"))?,
    ))?;
    let tls = Arc::new(
        ferrohealth_server::tls::ReloadableTls::new(&section)
            .map_err(|error| boxed(Box::new(error)))?,
    );
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("https://127.0.0.1:{}", tcp.local_addr()?.port());
    let app = axum::Router::new()
        .route("/token", axum::routing::post(issue))
        .route("/jwks", axum::routing::get(key_set))
        .with_state(Arc::new(Authority {
            issuer: Arc::clone(issuer),
            thumbprint: listener.client_thumbprint().to_owned(),
            jwks,
        }));
    tokio::spawn(ferrohealth_server::serve::serve_tls(
        tcp,
        app,
        tls,
        ferrohealth_health::lifecycle::Lifecycle::default(),
        std::future::pending(),
        Duration::ZERO,
        Duration::from_secs(1),
    ));
    Ok(origin)
}

/// Starts the reference CDR with the service identity granted its change
/// feed, seeded with [`EHRS`] EHRs of one note each; returns it and the
/// seeded EHR ids.
pub(super) async fn reference()
-> Result<(ferrotask_testkit::containers::Cdr, Vec<String>), ArmError> {
    let reference = cdr().await?;
    reference
        .grant_change_feed_to(ISSUER, SERVICE, SERVICE)
        .await?;
    let seeded = ferrotask_testkit::seed::Seeder::new(reference.base_url())
        .map_err(|error| ArmError::Token(Box::new(error)))?
        .seed(&ferrotask_testkit::seed::Plan {
            ehrs: EHRS,
            compositions_per_ehr: 1,
            concurrency: 8,
        })
        .await
        .map_err(|error| ArmError::Token(Box::new(error)))?;
    let ehrs = seeded
        .ehrs
        .iter()
        .map(|ehr| ehr.ehr_id.as_str().to_owned())
        .collect();
    Ok((reference, ehrs))
}

/// Restarts `reference` authenticated and over mutual TLS and starts the
/// token endpoint, serving the CDS client's key set `jwks`; writes the
/// CDR's root, the client identity and the service identity's assertion
/// key into `dir` and returns the token endpoint's origin.
pub(super) async fn secure(
    dir: &Path,
    issuer: &Arc<TestIssuer>,
    reference: &mut ferrotask_testkit::containers::Cdr,
    jwks: String,
) -> Result<String, ArmError> {
    let listener: TlsMaterial = reference
        .restart_authenticated_mutual_tls(issuer, "[authz.rbac]\nrole_issuers = [\"e2e\"]\n")
        .await?;
    std::fs::write(dir.join("cdr-ca.pem"), listener.ca())?;
    std::fs::write(
        dir.join("cdr-client.pem"),
        format!("{}{}", listener.client_certificate(), listener.client_key()),
    )?;
    std::fs::write(
        dir.join("service-key.pem"),
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65)
            .map_err(|error| ArmError::Token(Box::new(error)))?
            .serialize_pem(),
    )?;
    authority(dir, issuer, &listener, jwks).await
}
