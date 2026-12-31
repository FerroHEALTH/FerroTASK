// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The service identity's token (`docs/architecture.md` section 9.5).
//!
//! It is an OAuth 2.0 client credentials token (RFC 6749 §4.4) from the
//! CDR's authorization server, which `ferrohealth-smart` fetches, caches
//! and renews.
//!
//! [`ServiceToken`] hands it to the generated ITS-REST client as a bearer
//! credential (RFC 6750 §2.1). A token the CDR refuses with `401` is dropped,
//! so the adapter's one renewal asks the authorization server for a new one.
//! [`ServiceCdr`] is the adapter acting for it, the one a background lane
//! takes, so no background read can carry a person's exchanged token
//! (sections 9.5 and 11.3).

use std::sync::{Arc, Mutex, PoisonError};

use ferrohealth_smart::client::cache::{Token, TokenSource};
use ferrohealth_smart::client::{ClientCredentials, TokenError};
use ferrohealth_smart::scope::ScopeSet;
use http::HeaderValue;
use openehr_its::rest::client::{Credentials, CredentialsError, CredentialsProvider};

use crate::adapter::{BuildError, Config, ItsRestCdr, Location};
use crate::scoped::{ReadTemplates, ScopedTokens};

/// The scheme of an RFC 6750 §2.1 bearer credential, with its separator.
const BEARER: &str = "Bearer ";

/// The service identity's client credentials token, cheap to clone: clones
/// share one cache.
#[derive(Debug, Clone)]
pub struct ServiceToken {
    source: TokenSource,
    // The `Authorization` value last handed out, so a refusal drops exactly
    // that token and never one another caller has already renewed.
    served: Arc<Mutex<Option<HeaderValue>>>,
}

impl ServiceToken {
    /// Returns the token of the grant `credentials` describes; nothing is
    /// fetched until the first call.
    ///
    /// # Errors
    ///
    /// Returns [`TokenError`] when the token client cannot be built.
    pub fn new(credentials: ClientCredentials) -> Result<Self, TokenError> {
        TokenSource::new(credentials).map(Self::from)
    }

    /// Returns the scope the held token was granted: the token response's
    /// `scope`, else the requested scope an omitted one grants (RFC 6749
    /// §5.1); `None` while no token is held.
    #[must_use]
    pub fn granted_scope(&self) -> Option<ScopeSet> {
        self.source.granted_scope()
    }
}

impl From<TokenSource> for ServiceToken {
    fn from(source: TokenSource) -> Self {
        Self {
            source,
            served: Arc::new(Mutex::new(None)),
        }
    }
}

/// Returns the bare token `token` renders, the `Authorization` value without
/// its scheme; a `DPoP`-bound token has another scheme and is refused.
fn bare(token: &Token) -> Result<String, TokenError> {
    token
        .header()
        .to_str()
        .ok()
        .and_then(|value| value.strip_prefix(BEARER))
        .map(str::to_owned)
        .ok_or(TokenError::Unusable)
}

#[async_trait::async_trait]
impl CredentialsProvider for ServiceToken {
    async fn credentials(&self) -> Result<Credentials, CredentialsError> {
        let token = self.source.token().await.map_err(CredentialsError::new)?;
        let bare = bare(&token).map_err(CredentialsError::new)?;
        *self.served.lock().unwrap_or_else(PoisonError::into_inner) = Some(token.header().clone());
        Ok(Credentials::bearer(bare))
    }

    fn refused(&self) {
        let served = self
            .served
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(stale) = served {
            self.source.invalidate(&stale);
        }
    }
}

/// Why the adapter of a service identity was not built.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ServiceClientError {
    /// The identity's token source does not build.
    #[error("the service identity's token source does not build")]
    Token(#[source] TokenError),
    /// The CDR client does not build.
    #[error("the CDR client does not build")]
    Client(#[source] BuildError),
}

/// The CDR adapter acting for the service identity.
///
/// It is built only from a [`ServiceToken`], and a background read, the
/// change feed and the AQL poll take it, so none of them can run under a
/// person's token. Cheap to clone: clones share the pool and the token
/// cache.
///
/// A person's exchanged token never makes one:
///
/// ```compile_fail
/// use ferrotask_cdr::adapter::Config;
/// use ferrotask_cdr::credentials::ServiceCdr;
/// use ferrotask_cdr::onward::ActingFor;
///
/// fn background(config: &Config, person: ActingFor) -> ServiceCdr {
///     ServiceCdr::new(config, || None, person).unwrap()
/// }
/// ```
#[derive(Debug, Clone)]
pub struct ServiceCdr(ItsRestCdr);

impl ServiceCdr {
    /// Returns the adapter for the CDR `location` names, acting for `token`.
    ///
    /// # Errors
    ///
    /// Returns [`BuildError`] when the HTTP engine refuses the configuration.
    pub fn new(
        config: &Config,
        location: impl Location + 'static,
        token: ServiceToken,
    ) -> Result<Self, BuildError> {
        ItsRestCdr::new(config, location, token).map(Self)
    }

    /// Returns the adapter for the CDR `location` names, each port call under
    /// a token of `grant` that asks for the scope of that call alone, with
    /// read on the compositions of what `templates` names; the change feed
    /// and the discovery document are read under the scope of `grant`.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceClientError`] when the token client or the HTTP engine
    /// refuses the configuration.
    pub fn scoped(
        config: &Config,
        location: impl Location + 'static,
        grant: ClientCredentials,
        templates: impl ReadTemplates + 'static,
    ) -> Result<Self, ServiceClientError> {
        let own = ServiceToken::new(grant.clone()).map_err(ServiceClientError::Token)?;
        let cdr = ItsRestCdr::new(config, location, own).map_err(ServiceClientError::Client)?;
        Ok(Self(cdr.scoped(ScopedTokens::new(grant, templates))))
    }

    /// Returns the adapter, for the port calls the service identity makes.
    #[must_use]
    pub fn cdr(&self) -> &ItsRestCdr {
        &self.0
    }

    /// Returns the adapter itself, acting for the service identity.
    #[must_use]
    pub fn into_cdr(self) -> ItsRestCdr {
        self.0
    }
}
