// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The arm's authorization server: a token endpoint that issues the service
//! identity's bound tokens and exchanges a person's token for the CDR (RFC
//! 8693), and the CDS client's key set.
//!
//! An exchanged token names the subject token's `sub`, the scope the
//! request asks for, and an `exp` no later than the subject token's or 600
//! seconds ahead, so it passes the onward check of the person a caller's
//! token or a CDS client's user assertion names. No specification governs
//! the arm: our own design.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ferrotask_testkit::issuer::{AUDIENCE, TestIssuer};
use ferrotask_testkit::tls::TlsMaterial;

use super::{ACR, ArmError, SERVICE};

/// The longest an exchanged token lives, in seconds, within the onward
/// profile's `max_onward_lifetime`.
const EXCHANGED_LIFETIME: i64 = 600;

/// The token endpoint's state.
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
    expires_in: i64,
    issued_token_type: &'static str,
}

/// What a token exchange request asks for (RFC 8693 section 2.1).
#[derive(Debug, PartialEq, Eq)]
struct Exchange {
    /// The subject token's `sub`.
    subject: String,
    /// The requested `scope`.
    scope: String,
    /// The issued token's `exp`.
    exp: i64,
}

/// The claims of a subject token the exchange reads.
#[derive(serde::Deserialize)]
struct SubjectClaims {
    sub: String,
    exp: i64,
}

/// Reads the token exchange request `body` at the instant `now`; `None`
/// for a request that names no subject token or scope, or a subject token
/// that is no readable JWT.
fn exchange(body: &str, now: i64) -> Option<Exchange> {
    let field = |name: &str| {
        url::form_urlencoded::parse(body.as_bytes())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let token = field("subject_token")?;
    let payload = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    let claims: SubjectClaims = serde_json::from_slice(&payload).ok()?;
    Some(Exchange {
        subject: claims.sub,
        scope: field("scope")?,
        exp: claims.exp.min(now.saturating_add(EXCHANGED_LIFETIME)),
    })
}

async fn issue(
    axum::extract::State(authority): axum::extract::State<Arc<Authority>>,
    body: String,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    let now = jiff::Timestamp::now().as_second();
    let issued = if body.contains("token-exchange") {
        let Some(asked) = exchange(&body, now) else {
            return axum::http::StatusCode::BAD_REQUEST.into_response();
        };
        authority
            .issuer
            .person_token(
                &asked.subject,
                SERVICE,
                &asked.scope,
                ACR,
                &[AUDIENCE],
                asked.exp,
            )
            .map(|token| (token, asked.exp.saturating_sub(now)))
    } else {
        authority
            .issuer
            .bound_token(
                SERVICE,
                "__ferroehr.outbox",
                &["ADMIN"],
                &authority.thumbprint,
            )
            .map(|token| (token, EXCHANGED_LIFETIME))
    };
    match issued {
        Ok((access_token, expires_in)) => axum::Json(TokenAnswer {
            access_token,
            token_type: "Bearer",
            expires_in,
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
pub(super) async fn serve(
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

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    use super::{Exchange, exchange};

    fn body(claims: &str, scope: Option<&str>) -> String {
        let token = format!("e30.{}.c2ln", URL_SAFE_NO_PAD.encode(claims));
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair(
            "grant_type",
            "urn:ietf:params:oauth:grant-type:token-exchange",
        )
        .append_pair("subject_token", &token);
        if let Some(scope) = scope {
            form.append_pair("scope", scope);
        }
        form.finish()
    }

    #[test]
    fn an_exchange_names_the_subject_tokens_person_and_the_asked_scope() {
        assert_eq!(
            Some(Exchange {
                subject: "perf-clinician".to_owned(),
                scope: "user/aql-*.s".to_owned(),
                exp: 1_000_120,
            }),
            exchange(
                &body(
                    r#"{"sub":"perf-clinician","exp":1000120}"#,
                    Some("user/aql-*.s")
                ),
                1_000_000
            )
        );
    }

    #[test]
    fn an_exchanged_token_lives_at_most_600_seconds() {
        let asked = exchange(
            &body(
                r#"{"sub":"perf-nurse","exp":1014400}"#,
                Some("user/composition-*.r"),
            ),
            1_000_000,
        );
        assert_eq!(Some(1_000_600), asked.map(|asked| asked.exp));
    }

    #[test]
    fn an_exchange_without_a_scope_or_a_readable_subject_token_is_refused() {
        assert_eq!(
            None,
            exchange(&body(r#"{"sub":"perf-nurse","exp":1}"#, None), 0)
        );
        assert_eq!(None, exchange(&body("not json", Some("user/aql-*.s")), 0));
        assert_eq!(None, exchange("grant_type=x&scope=y", 0));
    }
}
