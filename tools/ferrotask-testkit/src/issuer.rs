// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The issuer the reference CDR trusts when the harness starts it with
//! authentication on ([`crate::containers::Cdr::restart_authenticated`]).
//!
//! The testkit holds the issuer's ML-DSA-65 signing key (RFC 9964 §5) and
//! hands the CDR its public key set and its RFC 8414 metadata as files, so
//! the CDR reaches no network to check a token (FerroEHR's
//! `[auth.issuer.<name>] jwks_file` and `[auth.smart] issuer_metadata_file`).
//! A case mints RFC 9068 access tokens with [`TestIssuer::token`] and
//! serves them from a token endpoint stub of its own. No specification
//! governs the harness: our own design.

use ferrohealth_smart::client::assertion::{AssertionError, AssertionKey, jwk_set};

/// The issuer identifier the CDR trusts.
pub const ISSUER: &str = "https://as.ferrotask.test";

/// The audience of its tokens: the openEHR REST API's `baseUrl` under the
/// CDR's configured public URL.
pub const AUDIENCE: &str = "https://cdr.ferrotask.test/ferroehr/rest/openehr/v1";

/// Where the key set is copied in the CDR container.
const JWKS: &str = "/etc/ferroehr-e2e/jwks.json";

/// Where the issuer's metadata is copied in the CDR container.
const METADATA: &str = "/etc/ferroehr-e2e/metadata.json";

/// The issuer could not be made.
#[derive(Debug, thiserror::Error)]
pub enum IssuerError {
    /// The signing key could not be generated.
    #[error("the issuer's signing key could not be generated")]
    Key(#[source] rcgen::Error),
    /// The key could not be read or used for a signature.
    #[error("the issuer's signing key does not sign")]
    Sign(#[source] AssertionError),
}

/// The issuer the authenticated CDR trusts, with its signing key.
#[derive(Debug)]
pub struct TestIssuer {
    key: AssertionKey,
}

impl TestIssuer {
    /// Returns an issuer with a fresh ML-DSA-65 key.
    ///
    /// # Errors
    ///
    /// Returns [`IssuerError`] when the key cannot be generated or read.
    pub fn new() -> Result<Self, IssuerError> {
        let pem = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65)
            .map_err(IssuerError::Key)?
            .serialize_pem();
        let key = AssertionKey::from_pem(pem.as_bytes(), None, Some("e2e-1".to_owned()))
            .map_err(IssuerError::Sign)?;
        Ok(Self { key })
    }

    /// Returns the access token [`TestIssuer::token`] returns, bound to the
    /// client certificate whose `x5t#S256` thumbprint is `thumbprint` by its
    /// `cnf` claim (RFC 8705 §3.1), so the CDR admits it only over mutual
    /// TLS with that certificate.
    ///
    /// # Errors
    ///
    /// Returns [`IssuerError::Sign`] when the signature fails.
    pub fn bound_token(
        &self,
        client: &str,
        scope: &str,
        roles: &[&str],
        thumbprint: &str,
    ) -> Result<String, IssuerError> {
        self.token(client, scope, roles, Some(thumbprint))
    }

    /// Returns an access token for the person `subject`, as an RFC 8693
    /// exchange issues one to the client `actor`: holding `scope`, its `act`
    /// naming the actor, `acr` the authentication assurance of the person's
    /// own login (RFC 9068 §2.2.1), for the audiences `audiences`, living
    /// until `exp`.
    ///
    /// # Errors
    ///
    /// Returns [`IssuerError::Sign`] when the signature fails.
    #[expect(
        clippy::disallowed_types,
        reason = "the test issuer writes its claim sets and metadata as the JSON documents the CDR reads"
    )]
    pub fn person_token(
        &self,
        subject: &str,
        actor: &str,
        scope: &str,
        acr: &str,
        audiences: &[&str],
        exp: i64,
    ) -> Result<String, IssuerError> {
        let now = jiff::Timestamp::now().as_second();
        let claims = serde_json::json!({
            "iss": ISSUER, "sub": subject, "client_id": actor, "aud": audiences,
            "iat": now, "exp": exp, "jti": format!("{subject}-{}", jiff::Timestamp::now().as_nanosecond()),
            "scope": scope, "acr": acr, "act": { "sub": actor }, "roles": ["USER"],
        });
        self.key.sign("at+jwt", &claims).map_err(IssuerError::Sign)
    }

    /// Returns an access token of the system client `client` holding the
    /// space-separated `scope` and the `roles`, living ten minutes (RFC 9068
    /// §2.2), bound by its `cnf` claim to the client certificate whose
    /// `x5t#S256` thumbprint is `thumbprint` when one is given (RFC 8705
    /// §3.1); the CDR reads the roles of an issuer its `[authz.rbac]
    /// role_issuers` names, `e2e` for this one.
    ///
    /// # Errors
    ///
    /// Returns [`IssuerError::Sign`] when the signature fails.
    #[expect(
        clippy::disallowed_types,
        reason = "the test issuer writes its claim sets and metadata as the JSON documents the CDR reads"
    )]
    pub fn token(
        &self,
        client: &str,
        scope: &str,
        roles: &[&str],
        thumbprint: Option<&str>,
    ) -> Result<String, IssuerError> {
        let now = jiff::Timestamp::now().as_second();
        let jti = format!("{client}-{}", jiff::Timestamp::now().as_nanosecond());
        let claims = match thumbprint {
            None => serde_json::json!({
                "iss": ISSUER, "sub": client, "client_id": client, "aud": AUDIENCE,
                "iat": now, "exp": now + 600, "jti": jti, "scope": scope, "roles": roles,
            }),
            Some(thumbprint) => serde_json::json!({
                "iss": ISSUER, "sub": client, "client_id": client, "aud": AUDIENCE,
                "iat": now, "exp": now + 600, "jti": jti, "scope": scope, "roles": roles,
                "cnf": { "x5t#S256": thumbprint },
            }),
        };
        self.key.sign("at+jwt", &claims).map_err(IssuerError::Sign)
    }

    /// Returns the CDR configuration that trusts this issuer, serves the
    /// discovery document and names the provider the deployment acts for,
    /// followed by `extra`, further TOML of the case.
    #[must_use]
    pub fn config(extra: &str) -> String {
        format!(
            r#"[server]
public_base_url = "https://cdr.ferrotask.test"

[auth.issuer.e2e]
issuer = "{ISSUER}"
jwks_file = "{JWKS}"
audience = ["{AUDIENCE}"]
algorithms = ["ML-DSA-65"]

[auth.smart]
discovery = true
issuer_metadata_file = "{METADATA}"

[authz.party_binding]
provider = {{ issuer = "urn:ferrotask:e2e:provider", id = "provider-1" }}

{extra}"#
        )
    }

    /// Returns the files the CDR reads this issuer from, each with its path
    /// in the container: the public key set and the metadata.
    #[expect(
        clippy::disallowed_types,
        reason = "the test issuer writes its claim sets and metadata as the JSON documents the CDR reads"
    )]
    #[must_use]
    pub fn files(&self) -> Vec<(String, Vec<u8>)> {
        let metadata = serde_json::json!({
            "issuer": ISSUER,
            "token_endpoint": format!("{ISSUER}/token"),
            "jwks_uri": format!("{ISSUER}/jwks"),
        });
        vec![
            (
                JWKS.to_owned(),
                jwk_set(&[&self.key]).to_string().into_bytes(),
            ),
            (METADATA.to_owned(), metadata.to_string().into_bytes()),
        ]
    }
}
