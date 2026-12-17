// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `[credentials]` section: the client credentials FerroTASK presents to
//! other services (`docs/architecture.md` sections 8.5 and 25.11).
//!
//! `[credentials.privacy_cdr]` is the privacy role's own CDR client
//! identity, which `erasure reconcile` uses and nothing else. Each CDR
//! client table holds two family tables: `oauth`, `ferrohealth-smart`'s
//! OAuth 2.0 client credentials table (RFC 6749 §4.4), and `tls`,
//! `ferrohealth-config`'s outbound TLS table read by `ferrohealth-server`'s
//! `TlsClient`. FerroTASK holds them to its own rules: the client
//! authenticates with a client assertion (`private_key_jwt`, RFC 7523 §2.2)
//! signed with ML-DSA-65 (RFC 9964 §5), its scope is the one FerroTASK
//! fixes, here the CDR's existence-check scope [`EXISTENCE_SCOPE`], which
//! reaches no other route, and the CDR's certificate is verified against
//! the table's own roots alone over TLS 1.3. With a `client_identity` in
//! `tls` the identity also presents that certificate over mutual TLS to the
//! token endpoint and the CDR, and takes only tokens bound to it (RFC 8705
//! §2, §3) (`docs/architecture.md` sections 9.5 and 26.4).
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
//! and its retry.
//! `[credentials.outbound]` is `ferrohealth-config`'s outbound TLS table for
//! an `https` call to a peer the runtime names, an event subscription's
//! endpoint (PROC 2.0.0 draft, rule R17): its own roots over TLS 1.3. No
//! specification governs the keys: our own design.

use std::sync::Arc;

use ferrohealth_config::tls::{TlsClientSection, TlsVersion};
use ferrohealth_server::tls_client::TlsClient;
use ferrohealth_smart::client::{ClientAuth, ClientCredentials, PresentedTls};
use ferrohealth_smart::config::ServerTls;
use ferrohealth_smart::config::credentials::OauthSection;
use ferrohealth_smart::config::endpoint::EndpointSection;
use ferrohealth_smart::config::onward::{OnwardLane, OnwardSection};
use ferrohealth_smart::jws::algorithm::Algorithm;
use ferrohealth_smart::kind::IssuerKind;
use serde::{Deserialize, Serialize};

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
    /// The TLS of an outbound `https` call to a peer the runtime names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outbound: Option<TlsClientSection>,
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
/// written: the family's OAuth 2.0 client table and its outbound TLS table.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CdrClientSection {
    /// The client credentials grant, `ferrohealth-smart`'s `oauth` table.
    pub oauth: OauthSection,
    /// The TLS of the CDR calls: the roots the CDR's certificate is
    /// verified against and the client identity presented over mutual TLS.
    #[serde(default)]
    pub tls: TlsClientSection,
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
    /// The client TLS of an outbound `https` call, when configured.
    pub outbound: Option<Arc<rustls::ClientConfig>>,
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
        let outbound = self.outbound.as_ref().map(outbound).transpose()?;
        Ok(CredentialsSettings {
            privacy_cdr,
            service_cdr,
            onward,
            systems,
            outbound,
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
        if !entry.endpoint.url.expose().starts_with("https://") {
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
    let oauth = &section.oauth;
    if oauth.client_auth != ClientAuth::PrivateKeyJwt {
        return Err(refused(
            table,
            "oauth.client_auth",
            "it must be private_key_jwt",
        ));
    }
    if oauth.client_secret.is_some() || oauth.client_secret_file.is_some() {
        return Err(refused(
            table,
            "oauth.client_secret",
            "the identity authenticates with a client assertion",
        ));
    }
    if !oauth.scope.trim().is_empty() {
        return Err(refused(
            table,
            "oauth.scope",
            "FerroTASK sets the identity's one scope",
        ));
    }
    if oauth.certificate_bound {
        return Err(refused(
            table,
            "oauth.certificate_bound",
            "a client_identity in tls binds the tokens to it",
        ));
    }
    if oauth.tls.names_material() {
        return Err(refused(
            table,
            "oauth.tls",
            "the token endpoint shares the CDR connection's tls",
        ));
    }
    if !oauth.token_endpoint.is_empty() && !oauth.token_endpoint.expose().starts_with("https://") {
        return Err(refused(
            table,
            "oauth.token_endpoint",
            "it must be an https URL",
        ));
    }
    let tls = cdr_tls(section, table)?;
    let mutual_tls = tls.certificate().is_some();
    let mut fixed = oauth.clone();
    scope.clone_into(&mut fixed.scope);
    fixed.certificate_bound = mutual_tls;
    let grant = fixed
        .resolve_sharing_tls(&ServerTls, &tls)
        .map_err(|source| Error::Oauth {
            key: format!("credentials.{table}.oauth"),
            source: Box::new(source),
        })?;
    // NOTE: docs/architecture.md section 26.4; every client assertion is ML-DSA-65 (RFC 9964 §5), and a classical key stops config check and the start.
    let ml_dsa = grant
        .assertion_keys
        .as_ref()
        .is_some_and(|ring| ring.current().algorithm() == Algorithm::MlDsa65);
    if !ml_dsa {
        return Err(refused(
            table,
            "oauth.private_key_file",
            "it must hold an ML-DSA-65 private key (RFC 9964 §5)",
        ));
    }
    Ok(PrivacyCdr {
        grant,
        tls: Box::new(rustls::ClientConfig::clone(tls.config())),
        mutual_tls,
    })
}

/// Builds `[credentials.outbound]`: TLS 1.3 alone, against the table's own
/// roots.
fn outbound(tls: &TlsClientSection) -> Result<Arc<rustls::ClientConfig>, Error> {
    let key = "credentials.outbound";
    if tls.min_version != TlsVersion::Tls13 {
        return Err(refused(
            "outbound",
            "min_version",
            "an outbound peer is reached over TLS 1.3 alone",
        ));
    }
    if tls.trust_roots_file.is_none() && tls.trust_roots_without_revocation_file.is_none() {
        return Err(refused(
            "outbound",
            "trust_roots_file",
            "an outbound peer's certificate is verified against the table's own roots",
        ));
    }
    let tls_refused = |source| Error::Tls {
        key: key.to_owned(),
        source: Box::new(source),
    };
    let client = TlsClient::read(key, tls).map_err(tls_refused)?;
    client
        .client_config(rustls::RootCertStore::empty())
        .map(Arc::new)
        .map_err(tls_refused)
}

/// The TLS of the CDR calls of `table`: TLS 1.3 alone, trusting the
/// table's roots alone, and presenting its client identity when one is
/// set.
fn cdr_tls(section: &CdrClientSection, table: &str) -> Result<PresentedTls, Error> {
    let key = format!("credentials.{table}.tls");
    if section.tls.min_version != TlsVersion::Tls13 {
        return Err(refused(
            table,
            "tls.min_version",
            "the CDR is reached over TLS 1.3 alone",
        ));
    }
    if section.tls.trust_roots_file.is_none()
        && section.tls.trust_roots_without_revocation_file.is_none()
    {
        return Err(refused(
            table,
            "tls.trust_roots_file",
            "the CDR's certificate is verified against the table's own roots",
        ));
    }
    let tls_refused = |source| Error::Tls {
        key: key.clone(),
        source: Box::new(source),
    };
    let client = TlsClient::read(&key, &section.tls).map_err(tls_refused)?;
    let config = client
        .client_config(rustls::RootCertStore::empty())
        .map_err(tls_refused)?;
    Ok(PresentedTls::new(
        Arc::new(config),
        client.certificate().cloned(),
    ))
}

#[cfg(test)]
impl PrivacyCdr {
    /// Returns an identity invented for a test: a client secret grant at a
    /// token endpoint no test reaches, over TLS 1.3 with no roots.
    pub(crate) fn invented() -> Self {
        let endpoint = ferrohealth_smart::client::Endpoint::Token(
            url::Url::parse("https://auth.example/token").unwrap(),
        );
        Self {
            grant: ClientCredentials::new(
                endpoint,
                "ferrotask-test".to_owned(),
                "invented-secret".to_owned().into(),
            ),
            tls: Box::new(
                ferrotask_cdr::adapter::client_tls(rustls::RootCertStore::empty()).unwrap(),
            ),
            mutual_tls: false,
        }
    }
}
