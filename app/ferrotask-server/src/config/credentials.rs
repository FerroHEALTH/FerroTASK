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
//! certificate is verified against `cdr_trust_roots_file`. No specification
//! governs the keys: our own design.

use std::path::PathBuf;

use ferrohealth_smart::client::assertion::AssertionKey;
use ferrohealth_smart::client::{ClientCredentials, Endpoint};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::config::error::Error;

/// The CDR's dedicated existence-check scope, the only one the privacy
/// role's identity holds (section 8.5).
pub const EXISTENCE_SCOPE: &str = "__ferroehr.ehr_existence";

/// The `[credentials]` section as written.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CredentialsSection {
    /// The privacy role's own CDR client identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub privacy_cdr: Option<PrivacyCdrSection>,
}

/// The `[credentials.privacy_cdr]` table as written.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrivacyCdrSection {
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

/// The privacy role's CDR client identity, resolved.
pub struct PrivacyCdr {
    /// The client credentials grant, asking for [`EXISTENCE_SCOPE`] only.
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
        let privacy_cdr = self.privacy_cdr.as_ref().map(privacy_cdr).transpose()?;
        Ok(CredentialsSettings { privacy_cdr })
    }
}

/// Returns the refusal of `key` under `rule`.
fn refused(key: &str, rule: &'static str) -> Error {
    Error::Value {
        key: format!("credentials.privacy_cdr.{key}"),
        rule,
    }
}

/// Resolves `[credentials.privacy_cdr]`.
fn privacy_cdr(section: &PrivacyCdrSection) -> Result<PrivacyCdr, Error> {
    let endpoint = match (&section.issuer, &section.token_endpoint) {
        (Some(issuer), None) => Endpoint::Issuer(issuer.clone()),
        (None, Some(token)) => {
            let url = Url::parse(token)
                .ok()
                .filter(|url| url.scheme() == "https")
                .ok_or_else(|| refused("token_endpoint", "it must be an https URL"))?;
            Endpoint::Token(url)
        }
        _ => {
            return Err(refused(
                "issuer",
                "exactly one of issuer and token_endpoint must be set",
            ));
        }
    };
    let pem = std::fs::read(&section.assertion_key_file)
        .map_err(|_unreadable| refused("assertion_key_file", "it must name a readable file"))?;
    let key = AssertionKey::from_pem(&pem, None, section.assertion_key_id.clone()).map_err(
        |_unsupported| {
            refused(
                "assertion_key_file",
                "it must hold a supported private key in PEM",
            )
        },
    )?;
    let mut grant =
        ClientCredentials::with_private_key_jwt(endpoint, section.client_id.clone(), key);
    grant.scope = Some(EXISTENCE_SCOPE.to_owned());
    let roots = roots(&section.cdr_trust_roots_file)?;
    Ok(PrivacyCdr { grant, roots })
}

/// Reads the PEM roots at `path`.
fn roots(path: &std::path::Path) -> Result<rustls::RootCertStore, Error> {
    let rule = "it must name a readable PEM bundle of certificates";
    let mut store = rustls::RootCertStore::empty();
    let certificates = CertificateDer::pem_file_iter(path)
        .map_err(|_unreadable| refused("cdr_trust_roots_file", rule))?;
    for certificate in certificates {
        let certificate =
            certificate.map_err(|_unreadable| refused("cdr_trust_roots_file", rule))?;
        store
            .add(certificate)
            .map_err(|_refused| refused("cdr_trust_roots_file", rule))?;
    }
    if store.is_empty() {
        return Err(refused("cdr_trust_roots_file", rule));
    }
    Ok(store)
}
