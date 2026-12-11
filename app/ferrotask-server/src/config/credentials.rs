// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[credentials]` section: the client credentials FerroTASK presents to
//! other services (`docs/architecture.md` sections 8.5 and 25.11).
//!
//! `[credentials.privacy_cdr]` is the privacy role's own CDR client
//! identity, which `erasure reconcile` uses and nothing else. It is an OAuth
//! 2.0 client credentials grant (RFC 6749 §4.4) through `ferrohealth-smart`,
//! authenticated with a client assertion (`private_key_jwt`, RFC 7523 §2.2),
//! and it asks for exactly one scope, the CDR's existence-check scope
//! [`EXISTENCE_SCOPE`], which reaches no other route. The private key is
//! read only from `assertion_key_file`, never set inline, and the CDR's
//! certificate is verified against `cdr_trust_roots_file`.
//! `[credentials.service_cdr]` is FerroTASK's service identity on the CDR,
//! of the same shape, which the change feed reader reads under: it asks for
//! the CDR's outbox scope [`OUTBOX_SCOPE`], which the product scope does not
//! reach (section 9.3). No specification governs the keys: our own design.

use std::path::PathBuf;

use ferrohealth_smart::client::assertion::AssertionKey;
use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use ferrohealth_smart::scope::ScopeSet;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::config::error::Error;

/// The CDR's dedicated existence-check scope, the only one the privacy
/// role's identity holds (section 8.5).
pub const EXISTENCE_SCOPE: &str = "__ferroehr.ehr_existence";

/// The CDR's change feed scope, which the feed routes need (section 9.3).
pub const OUTBOX_SCOPE: &str = "__ferroehr.outbox";

/// The `[credentials]` section as written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CredentialsSection {
    /// The privacy role's own CDR client identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub privacy_cdr: Option<CdrClientSection>,
    /// FerroTASK's service identity on the CDR.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_cdr: Option<CdrClientSection>,
}

/// A `[credentials.privacy_cdr]` or `[credentials.service_cdr]` table as
/// written.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CdrClientSection {
    /// The authorization server's issuer, whose metadata names the token
    /// endpoint (RFC 8414); one of `issuer` and `token_endpoint`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    /// The token endpoint itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_endpoint: Option<String>,
    /// The client identifier the CDR's authorization server registered.
    pub client_id: String,
    /// The PEM private key the client assertion is signed with.
    pub assertion_key_file: PathBuf,
    /// The `kid` the public half is published under; absent: its RFC 7638
    /// thumbprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assertion_key_id: Option<String>,
    /// The PEM bundle of roots the CDR's certificate is verified against.
    pub cdr_trust_roots_file: PathBuf,
}

/// A CDR client identity, resolved: the privacy role's, asking for
/// [`EXISTENCE_SCOPE`] only, or the service identity's, asking for
/// [`OUTBOX_SCOPE`].
pub struct PrivacyCdr {
    /// The client credentials grant, asking for its one scope.
    pub grant: ClientCredentials,
    /// The roots the CDR's certificate is verified against.
    pub roots: rustls::RootCertStore,
}

impl std::fmt::Debug for PrivacyCdr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivacyCdr")
            .field("client_id", &self.grant.client_id)
            .field("scope", &self.grant.scope)
            .finish_non_exhaustive()
    }
}

/// The `[credentials]` section, resolved.
#[derive(Debug, Default)]
pub struct CredentialsSettings {
    /// The privacy role's CDR client identity, when one is configured.
    pub privacy_cdr: Option<PrivacyCdr>,
    /// The service identity's CDR client, when one is configured.
    pub service_cdr: Option<PrivacyCdr>,
}

impl CredentialsSection {
    /// Resolves the section, reading its key and roots files.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Value`] for an endpoint that is set twice or not at
    /// all or is no `https` URL, a key file that does not read or holds no
    /// supported private key, and a roots file that does not read or holds
    /// no certificate.
    pub fn resolve(&self) -> Result<CredentialsSettings, Error> {
        let privacy_cdr = self
            .privacy_cdr
            .as_ref()
            .map(|section| client(section, "privacy_cdr", EXISTENCE_SCOPE))
            .transpose()?;
        let service_cdr = self
            .service_cdr
            .as_ref()
            .map(|section| client(section, "service_cdr", OUTBOX_SCOPE))
            .transpose()?;
        Ok(CredentialsSettings {
            privacy_cdr,
            service_cdr,
        })
    }
}

/// Returns the refusal of `key` of the table `table` under `rule`.
fn refused(table: &str, key: &str, rule: &'static str) -> Error {
    Error::Value {
        key: format!("credentials.{table}.{key}"),
        rule,
    }
}

/// Resolves the CDR client table `table`, asking for `scope` only.
fn client(section: &CdrClientSection, table: &str, scope: &str) -> Result<PrivacyCdr, Error> {
    let endpoint = match (&section.issuer, &section.token_endpoint) {
        (Some(issuer), None) => Endpoint::Issuer(issuer.clone()),
        (None, Some(token)) => {
            let url = Url::parse(token)
                .ok()
                .filter(|url| url.scheme() == "https")
                .ok_or_else(|| refused(table, "token_endpoint", "it must be an https URL"))?;
            Endpoint::Token(url)
        }
        _ => {
            return Err(refused(
                table,
                "issuer",
                "exactly one of issuer and token_endpoint must be set",
            ));
        }
    };
    let pem = std::fs::read(&section.assertion_key_file).map_err(|_unreadable| {
        refused(table, "assertion_key_file", "it must name a readable file")
    })?;
    let key = AssertionKey::from_pem(&pem, None, section.assertion_key_id.clone()).map_err(
        |_unsupported| {
            refused(
                table,
                "assertion_key_file",
                "it must hold a supported private key in PEM",
            )
        },
    )?;
    let mut grant =
        ClientCredentials::with_private_key_jwt(endpoint, section.client_id.clone(), key);
    grant.scope = Some(fixed_scope(scope));
    let roots = roots(table, &section.cdr_trust_roots_file)?;
    Ok(PrivacyCdr { grant, roots })
}

/// Returns the scope set of the one fixed scope token `token`.
#[expect(
    clippy::expect_used,
    reason = "callers pass EXISTENCE_SCOPE or OUTBOX_SCOPE, each one token of the RFC 6749 §3.3 character set"
)]
fn fixed_scope(token: &str) -> ScopeSet {
    ScopeSet::parse(token).expect("a fixed scope should be one RFC 6749 §3.3 token")
}

/// Reads the PEM roots at `path`.
fn roots(table: &str, path: &std::path::Path) -> Result<rustls::RootCertStore, Error> {
    let rule = "it must name a readable PEM bundle of certificates";
    let mut store = rustls::RootCertStore::empty();
    let certificates = CertificateDer::pem_file_iter(path)
        .map_err(|_unreadable| refused(table, "cdr_trust_roots_file", rule))?;
    for certificate in certificates {
        let certificate =
            certificate.map_err(|_unreadable| refused(table, "cdr_trust_roots_file", rule))?;
        store
            .add(certificate)
            .map_err(|_refused| refused(table, "cdr_trust_roots_file", rule))?;
    }
    if store.is_empty() {
        return Err(refused(table, "cdr_trust_roots_file", rule));
    }
    Ok(store)
}
