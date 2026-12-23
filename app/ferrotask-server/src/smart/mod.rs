// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! FerroTASK as a SMART App Launch 2.2.0 resource server, over
//! `ferrohealth-smart` (`docs/architecture.md` section 11.5).
//!
//! The crate checks every access token: the signature against the key set
//! of an issuer `[auth]` names, read when the first token needs it, with
//! ML-DSA alone under `post_quantum_only` (section 26.4), and `iss`, `aud`,
//! `exp` and `nbf` (RFC 9068 §4). This module holds what is FerroTASK's own:
//! the scope table of the REST API ([`table`]), the layer that applies it
//! with the roles of the `roles` runtime setting and its problem refusals
//! ([`guard`]), the discovery document that names the authorization server
//! ([`configuration`]), and the CDS Hooks client JWT check per trusted client
//! of the `cds_clients` runtime setting ([`cds`]).

pub mod cds;
pub mod configuration;
pub mod guard;
pub mod honours;
pub mod table;
pub mod user;

use std::sync::Arc;

use ferrohealth_smart::guard::Gate;
use ferrohealth_smart::resource::{IssuerSet, ResourceError, ResourceServer};

use crate::config::auth::AuthSettings;

/// The realm every challenge names when `[auth] realm` names none.
pub const REALM: &str = "ferrotask";

/// A resource server FerroTASK cannot start with.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SmartError {
    /// An issuer's settings break a rule of `ferrohealth-smart`.
    #[error("the authorization server {issuer} is refused")]
    Issuer {
        /// The issuer identifier.
        issuer: String,
        /// What the resource server reported.
        #[source]
        source: Box<ResourceError>,
    },
}

/// The started resource server: the credentials every API route admits.
#[derive(Debug, Clone)]
pub struct Smart {
    /// The gate in front of the REST API.
    gate: Gate,
    /// The role that names an administrator.
    administrator_claim: Option<String>,
    /// The public base URL.
    public_url: Option<String>,
    /// The discovery document, when an issuer has metadata to describe.
    discovery: Option<configuration::Discovery>,
}

impl Smart {
    /// Returns the resource server `auth` describes, each issuer's metadata
    /// and key set read when its first token arrives, so start never waits
    /// on the authorization server.
    ///
    /// With no issuer the gate admits no token: every API route answers
    /// `401` while the health routes stay served.
    ///
    /// # Errors
    ///
    /// Returns [`SmartError::Issuer`] for an issuer whose settings break a
    /// rule.
    pub fn new(auth: &AuthSettings) -> Result<Self, SmartError> {
        let mut issuers = IssuerSet::new();
        let mut realm = None;
        let mut discovery = None;
        if let Some(resolved) = &auth.resolved {
            for settings in &resolved.issuers {
                let issuer = settings.issuer.clone();
                let server = ResourceServer::lazy(settings.clone()).map_err(|source| {
                    SmartError::Issuer {
                        issuer,
                        source: Box::new(source),
                    }
                })?;
                let server = Arc::new(server);
                let described = auth
                    .described
                    .as_ref()
                    .is_some_and(|described| described.issuer() == server.settings().issuer);
                if described {
                    discovery = Some(configuration::Discovery::new(Arc::clone(&server), resolved));
                }
                issuers = issuers.with_lazy(server);
            }
            realm.clone_from(&resolved.realm);
        }
        let gate = Gate::open()
            .with_bearer(Arc::new(issuers))
            .with_realm(realm.unwrap_or_else(|| REALM.to_owned()));
        Ok(Self {
            gate,
            administrator_claim: auth.administrator_claim.clone(),
            public_url: auth.public_url.clone(),
            discovery,
        })
    }

    /// Returns this resource server honouring each caller's grant by
    /// `honours` ([`honours`]).
    #[must_use]
    pub fn with_honours(mut self, honours: honours::Honours) -> Self {
        self.gate = self.gate.with_honoured(move |caller| honours.of(caller));
        self
    }

    /// Returns the gate in front of the REST API.
    #[must_use]
    pub const fn gate(&self) -> &Gate {
        &self.gate
    }

    /// Returns the role that names an administrator.
    #[must_use]
    pub fn administrator_claim(&self) -> Option<&str> {
        self.administrator_claim.as_deref()
    }

    /// Returns the discovery document, or `None` when no issuer has metadata
    /// to describe.
    #[must_use]
    pub const fn discovery(&self) -> Option<&configuration::Discovery> {
        self.discovery.as_ref()
    }

    /// Returns the public base URL, without a terminating `/`.
    #[must_use]
    pub fn public_url(&self) -> Option<&str> {
        self.public_url.as_deref()
    }
}
