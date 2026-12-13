// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[credentials]` section: the client credentials FerroTASK presents to
//! other services (`docs/architecture.md` sections 8.5 and 25.11).
//!
//! `[credentials.privacy_cdr]` is the privacy role's own CDR client
//! identity, which `erasure reconcile` uses and nothing else. It is an OAuth
//! 2.0 client credentials grant (RFC 6749 §4.4) through `ferrohealth-smart`,
//! authenticated with a client assertion (`private_key_jwt`, RFC 7523 §2.2)
//! signed with ML-DSA-65 (RFC 9964 §5), and it asks for exactly one scope,
//! the CDR's existence-check scope [`EXISTENCE_SCOPE`], which reaches no
//! other route. The private key is read only from `assertion_key_file`,
//! never set inline; a classical key is refused, and no table takes a
//! client secret. The CDR's certificate is verified against
//! `cdr_trust_roots_file`. With `client_certificate_file` and
//! `client_key_file` the identity also presents that certificate over
//! mutual TLS to the token endpoint and the CDR, and takes only tokens bound
//! to it (RFC 8705 §2, §3) (`docs/architecture.md` sections 9.5 and 26.4).
//! `[credentials.service_cdr]` is FerroTASK's service identity on the CDR,
//! of the same shape, which the change feed reader reads under: it asks for
//! the CDR's outbox scope [`OUTBOX_SCOPE`], which the product scope does not
//! reach (section 9.3). `[credentials.onward]` is the CDR authorization
//! server's token exchange, `ferrohealth-smart`'s onward table, through which
//! a person's calls reach the CDR under that person's identity (sections 9.5
//! and 11.3); FerroTASK authenticates to it as the service identity's client,
//! so it needs `[credentials.service_cdr]`, and its scope is the `cdr`
//! runtime setting's ceiling, never a key of the table.
//! `[[credentials.systems]]` is one entry per external system or
//! organisation FerroTASK dispatches to (section 7.6): its `service` name or
//! its `organisation`'s `PARTY_REF`, and its `endpoint`, the family's
//! outbound table with the system's origin `url`, its TLS, its credential
//! and its retry. No specification governs the keys: our own design.

use std::path::PathBuf;

use std::sync::Arc;

use ferrohealth_smart::client::assertion::AssertionKey;
use ferrohealth_smart::client::{ClientCredentials, Endpoint, PresentedTls, Tls};
use ferrohealth_smart::config::endpoint::EndpointSection;
use ferrohealth_smart::config::onward::{OnwardLane, OnwardSection};
use ferrohealth_smart::jws::algorithm::Algorithm;
use ferrohealth_smart::kind::IssuerKind;
use ferrohealth_smart::scope::ScopeSet;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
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
    /// The CDR authorization server's token exchange for a person's calls.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub onward: Option<OnwardSection>,
    /// The outbound client of each external system or organisation.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub systems: Vec<SystemSection>,
}

/// One `[[credentials.systems]]` entry as written.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SystemSection {
    /// The system, by the name a `SYSTEM_CALL.service` gives; one of
    /// `service` and `organisation`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// The organisation, by the `PARTY_REF` an external request's
    /// `recipient.organisation` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organisation: Option<OrganisationSection>,
    /// The outbound client: the origin every endpoint of the target lies
    /// under, its TLS, its credential and its retry.
    pub endpoint: EndpointSection,
}

/// An organisation's `PARTY_REF`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OrganisationSection {
    /// The `PARTY_REF`'s namespace.
    pub namespace: String,
    /// The `PARTY_REF`'s id.
    pub id: String,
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
    /// The PEM client certificate chain presented over mutual TLS; set with
    /// `client_key_file`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_certificate_file: Option<PathBuf>,
    /// The PEM private key of that certificate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_key_file: Option<PathBuf>,
}

/// A CDR client identity, resolved: the privacy role's, asking for
/// [`EXISTENCE_SCOPE`] only, or the service identity's, asking for
/// [`OUTBOX_SCOPE`].
#[derive(Clone)]
pub struct PrivacyCdr {
    /// The client credentials grant, asking for its one scope.
    pub grant: ClientCredentials,
    /// The TLS of its CDR calls: the configured roots, and the client
    /// certificate under mutual TLS.
    pub tls: Box<rustls::ClientConfig>,
    /// Whether it presents a client certificate, and so takes only tokens
    /// bound to it.
    pub mutual_tls: bool,
}

impl std::fmt::Debug for PrivacyCdr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivacyCdr")
            .field("client_id", &self.grant.client_id)
            .field("scope", &self.grant.scope)
            .field("mutual_tls", &self.mutual_tls)
            .finish_non_exhaustive()
    }
}

/// The `[credentials.onward]` table, resolved: the client of the token
/// exchange and the CDR as its target, with the issuer it exchanges for.
#[derive(Debug)]
pub struct OnwardCdr {
    /// The client and the target, the scope left to the ceiling.
    pub lane: OnwardLane,
    /// The issuer whose tokens it exchanges.
    pub issuer: String,
}

/// The `[credentials]` section, resolved.
#[derive(Debug, Default)]
pub struct CredentialsSettings {
    /// The privacy role's CDR client identity, when one is configured.
    pub privacy_cdr: Option<PrivacyCdr>,
    /// The service identity's CDR client, when one is configured.
    pub service_cdr: Option<PrivacyCdr>,
    /// The token exchange for a person's calls, when one is configured.
    pub onward: Option<OnwardCdr>,
    /// The outbound table of each external system or organisation, by
    /// whom it addresses.
    pub systems: std::collections::BTreeMap<crate::dispatch::Addressee, EndpointSection>,
}

impl CredentialsSection {
    /// Resolves the section, reading its key and roots files.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Value`] for an endpoint that is set twice or not at
    /// all or is no `https` URL, a key file that does not read or holds no
    /// supported private key, and a roots file that does not read or holds
    /// no certificate; and for an `onward` table without
    /// `[credentials.service_cdr]`, with a `scope`, of a `federation`
    /// issuer, or that `ferrohealth-smart` refuses.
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
        let onward = self
            .onward
            .as_ref()
            .map(|section| onward(section, service_cdr.as_ref()))
            .transpose()?;
        let systems = systems(&self.systems)?;
        Ok(CredentialsSettings {
            privacy_cdr,
            service_cdr,
            onward,
            systems,
        })
    }
}

/// Resolves `[[credentials.systems]]`: each entry names one service or one
/// organisation, none twice, with an `https` origin.
fn systems(
    entries: &[SystemSection],
) -> Result<std::collections::BTreeMap<crate::dispatch::Addressee, EndpointSection>, Error> {
    let mut systems = std::collections::BTreeMap::new();
    for entry in entries {
        let addressee = match (&entry.service, &entry.organisation) {
            (Some(service), None) if !service.is_empty() => {
                crate::dispatch::Addressee::Service(service.clone())
            }
            (None, Some(organisation)) => crate::dispatch::Addressee::Organisation(
                ferrotask_engine::automation::load::Organisation {
                    namespace: organisation.namespace.clone(),
                    id: organisation.id.clone(),
                },
            ),
            _ => {
                return Err(refused(
                    "systems",
                    "service",
                    "each entry names exactly one of service and organisation",
                ));
            }
        };
        if Url::parse(entry.endpoint.url.expose())
            .ok()
            .is_none_or(|url| url.scheme() != "https")
        {
            return Err(refused(
                "systems",
                "endpoint.url",
                "a system's origin must be an https URL",
            ));
        }
        if systems.insert(addressee, entry.endpoint.clone()).is_some() {
            return Err(refused(
                "systems",
                "service",
                "no service or organisation is named twice",
            ));
        }
    }
    Ok(systems)
}

/// Resolves the `onward` table, authenticating as `service`'s client.
fn onward(section: &OnwardSection, service: Option<&PrivacyCdr>) -> Result<OnwardCdr, Error> {
    let service = service.ok_or_else(|| {
        refused(
            "onward",
            "issuer",
            "it authenticates as [credentials.service_cdr], which must be set",
        )
    })?;
    if !section.scope.trim().is_empty() {
        return Err(refused(
            "onward",
            "scope",
            "the scope ceiling is the cdr runtime setting's scope_ceiling",
        ));
    }
    if section.kind.is_some_and(|kind| kind != IssuerKind::Smart) {
        return Err(refused(
            "onward",
            "kind",
            "the CDR's authorization server is a SMART issuer",
        ));
    }
    let mut credentials = service.grant.clone();
    credentials.scope = None;
    let lane = section
        .resolve(credentials)
        .map_err(|source| Error::Onward {
            source: Box::new(source),
        })?;
    Ok(OnwardCdr {
        lane,
        issuer: section.issuer.expose().to_owned(),
    })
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
    // NOTE: docs/architecture.md section 26.4; every client assertion is ML-DSA-65 (RFC 9964 §5), and a classical key stops config check and the start.
    if key.algorithm() != Algorithm::MlDsa65 {
        return Err(refused(
            table,
            "assertion_key_file",
            "it must hold an ML-DSA-65 private key (RFC 9964 §5)",
        ));
    }
    let mut grant =
        ClientCredentials::with_private_key_jwt(endpoint, section.client_id.clone(), key);
    grant.scope = Some(fixed_scope(scope));
    let roots = roots(table, &section.cdr_trust_roots_file)?;
    let tls_refused = |source| Error::Tls {
        key: format!("credentials.{table}.client_key_file"),
        source,
    };
    let identity = match (&section.client_certificate_file, &section.client_key_file) {
        (None, None) => None,
        (Some(certificate), Some(key)) => Some(client_identity(table, certificate, key)?),
        _ => {
            return Err(refused(
                table,
                "client_certificate_file",
                "client_certificate_file and client_key_file are set together",
            ));
        }
    };
    let mutual_tls = identity.is_some();
    let tls = match identity {
        None => ferrotask_cdr::adapter::client_tls(roots).map_err(tls_refused)?,
        Some((chain, key)) => {
            let leaf = chain.first().cloned();
            let tls = ferrotask_cdr::adapter::client_tls_presenting(roots, chain, key)
                .map_err(tls_refused)?;
            grant.tls = Tls {
                presented: Some(PresentedTls::new(Arc::new(tls.clone()), leaf)),
                ..Tls::default()
            };
            grant = grant.with_certificate_binding();
            tls
        }
    };
    Ok(PrivacyCdr {
        grant,
        tls: Box::new(tls),
        mutual_tls,
    })
}

/// Reads the client certificate chain at `certificate` and its key at `key`.
fn client_identity(
    table: &str,
    certificate: &std::path::Path,
    key: &std::path::Path,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), Error> {
    let rule = "it must name a readable PEM certificate chain";
    let chain = CertificateDer::pem_file_iter(certificate)
        .map_err(|_unreadable| refused(table, "client_certificate_file", rule))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_unreadable| refused(table, "client_certificate_file", rule))?;
    if chain.is_empty() {
        return Err(refused(table, "client_certificate_file", rule));
    }
    let key = PrivateKeyDer::from_pem_file(key).map_err(|_unreadable| {
        refused(
            table,
            "client_key_file",
            "it must name a readable PEM private key",
        )
    })?;
    Ok((chain, key))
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
