// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The CDS Hooks client JWT check, per trusted client of the `cds_clients`
//! runtime setting (`docs/architecture.md` sections 11.2 and 25.11).
//!
//! `ferrohealth-smart`'s `resource::cds_hooks` makes every check of CDS
//! Hooks 2.0.1, Trusting CDS Clients: `alg`, `kid` and `typ` in the header,
//! the `iss` on the allow-list, the key from an allow-listed `jku` or from
//! the client's own key set, the `aud` equal to the URL of the endpoint
//! invoked, `exp` and `iat` within the client's clock tolerance, and the
//! `jti` unseen. FerroTASK builds one check per client, since each client
//! carries its own clock tolerance, from the settings the request reads,
//! and records every `jti` in the one [`ReplayStore`] all replicas share.
//! The `iss` is read before the signature only to pick the client's check
//! (RFC 7519 §7.2), which checks it again.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use ferrohealth_config::units::Duration;
use ferrohealth_smart::jws::algorithm::Algorithm;
use ferrohealth_smart::resource::cds_hooks::config::{CdsClientEntry, CdsHooksSection};
use ferrohealth_smart::resource::cds_hooks::{
    CdsClient, CdsConfigError, CdsHooks, CdsRefusal, Endpoint,
};
use ferrohealth_smart::sender::replay::{ProofId, ReplayStore, ReplayStoreError};
use ferrotask_store::store::Store;
use http::StatusCode;

use crate::settings::snapshot::SettingsCache;
use ferrotask_operator_api::settings::schema::CdsClient as TrustedClient;

/// The algorithms a CDS client's JWT may use: ES384 and RS384, the two CDS
/// Hooks 2.0.1 recommends, and the three ML-DSA parameter sets (RFC 9964
/// §5, section 26).
pub const ALGORITHMS: [Algorithm; 5] = [
    Algorithm::Es384,
    Algorithm::Rs384,
    Algorithm::MlDsa44,
    Algorithm::MlDsa65,
    Algorithm::MlDsa87,
];

/// Returns the algorithms `client`'s JWT may use: those of [`ALGORITHMS`]
/// its `algorithms` names, or all of them when it names none.
///
/// A name outside [`ALGORITHMS`] admits nothing, so a client's list only
/// ever narrows the default one (owner decision 17, section 26.4).
#[must_use]
pub fn algorithms(client: &TrustedClient) -> Vec<Algorithm> {
    match &client.algorithms {
        None => ALGORITHMS.to_vec(),
        Some(names) => ALGORITHMS
            .into_iter()
            .filter(|algorithm| names.iter().any(|name| name == algorithm.name()))
            .collect(),
    }
}

/// Where the trusted clients are read from.
pub trait Clients: Send + Sync + 'static {
    /// Returns the trusted clients; none while the settings cannot be
    /// served.
    fn clients(&self) -> Vec<TrustedClient>;
}

impl Clients for SettingsCache {
    fn clients(&self) -> Vec<TrustedClient> {
        // NOTE: docs/architecture.md section 25.11: settings that cannot be served trust no client.
        self.current()
            .map_or_default(|snapshot| snapshot.groups().cds_clients.clone())
    }
}

/// Why a CDS client's call is not admitted. No variant carries the token
/// or a claim value.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CdsCheck {
    /// `[auth] public_url` is not set, so no endpoint URL can be named.
    #[error("auth.public_url is not set, so no CDS client JWT can name an endpoint")]
    NoPublicUrl,
    /// The trusted client the JWT names breaks a rule of the check.
    #[error("the trusted CDS client's settings do not build a check")]
    Client(#[source] Arc<CdsConfigError>),
    /// The JWT fails a check.
    #[error(transparent)]
    Refused(#[from] CdsRefusal),
}

impl CdsCheck {
    /// Returns the status a CDS Service answers with: `503` when the check
    /// cannot be made (a key set or the replay store that cannot be read,
    /// no public URL, a client's settings that build no check), so no JWT
    /// is admitted unchecked, and `401` otherwise (section 11.2).
    #[must_use]
    pub const fn status(&self) -> StatusCode {
        match self {
            Self::NoPublicUrl | Self::Client(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::Refused(refusal) => refusal.status(),
        }
    }
}

/// The checks of one client list, by `iss`.
type Checks = BTreeMap<String, Result<Arc<CdsHooks>, Arc<CdsConfigError>>>;

/// The CDS client JWT check of FerroTASK's CDS Service.
pub struct CdsTrust {
    /// The public base URL each endpoint URL is built under.
    base: Option<String>,
    /// Where the trusted clients are read from.
    clients: Arc<dyn Clients>,
    /// Where each `jti` is recorded.
    replay: Arc<dyn ReplayStore>,
    /// The checks of the client list last read, rebuilt when it changes.
    built: Mutex<Option<(Vec<TrustedClient>, Arc<Checks>)>>,
}

impl std::fmt::Debug for CdsTrust {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CdsTrust")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl CdsTrust {
    /// Returns the check of the clients `clients` lists, the endpoint URLs
    /// under `base`, each `jti` recorded in `replay`.
    #[must_use]
    pub fn new(
        base: Option<String>,
        clients: Arc<dyn Clients>,
        replay: Arc<dyn ReplayStore>,
    ) -> Self {
        Self {
            base,
            clients,
            replay,
            built: Mutex::new(None),
        }
    }

    /// Returns the URL of `endpoint`, the `aud` a client's JWT names, or
    /// `None` without a public URL.
    #[must_use]
    pub fn audience(&self, endpoint: &Endpoint) -> Option<String> {
        let base = self.base.as_deref()?;
        Some(match endpoint {
            Endpoint::Service(id) => format!("{base}/cds-services/{id}"),
            Endpoint::Feedback(id) => format!("{base}/cds-services/{id}/feedback"),
            _ => format!("{base}/cds-services"),
        })
    }

    /// Returns the client whose JWT `token` is, presented on a call to
    /// `endpoint`, once every check passes and its `jti` is recorded.
    ///
    /// # Errors
    ///
    /// [`CdsCheck::NoPublicUrl`] without a public URL,
    /// [`CdsCheck::Client`] when the named client's settings build no
    /// check, and [`CdsCheck::Refused`] with the first check that fails,
    /// an `iss` no trusted client carries among them.
    pub async fn verify(&self, token: &str, endpoint: &Endpoint) -> Result<CdsClient, CdsCheck> {
        let base = self.base.as_deref().ok_or(CdsCheck::NoPublicUrl)?;
        // NOTE: RFC 7519 §7.2: the iss is read before the signature only to select the check, which verifies it.
        let issuer = ferrohealth_smart::jws::compact::decode(token)
            .map_err(|_malformed| CdsRefusal::Malformed)?
            .unverified_issuer()
            .map_err(|_malformed| CdsRefusal::Malformed)?
            .ok_or(CdsRefusal::Issuer)?;
        let checks = self.checks(base);
        let check = match checks.get(&issuer) {
            None => return Err(CdsRefusal::Issuer.into()),
            Some(Err(error)) => {
                tracing::error!(error = %error, "a trusted CDS client's settings build no check");
                return Err(CdsCheck::Client(Arc::clone(error)));
            }
            Some(Ok(check)) => Arc::clone(check),
        };
        Ok(check.verify(token, endpoint).await?)
    }

    /// Returns the checks of the current client list, rebuilt when it
    /// differs from the list they were built from.
    fn checks(&self, base: &str) -> Arc<Checks> {
        let clients = self.clients.clients();
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((list, checks)) = built.as_ref()
            && *list == clients
        {
            return Arc::clone(checks);
        }
        let checks: Arc<Checks> = Arc::new(
            clients
                .iter()
                .map(|client| {
                    let check = build(base, client)
                        .map(|check| Arc::new(check.with_replay_store(Arc::clone(&self.replay))))
                        .map_err(Arc::new);
                    (client.iss.clone(), check)
                })
                .collect(),
        );
        *built = Some((clients, Arc::clone(&checks)));
        checks
    }
}

/// Returns the check of the one client `client`, its endpoint URLs under
/// `base`.
fn build(base: &str, client: &TrustedClient) -> Result<CdsHooks, CdsConfigError> {
    let entry = CdsClientEntry {
        iss: client.iss.clone(),
        jku: client.jku.clone(),
        jwks_uri: client.jwks_uri.clone().unwrap_or_default(),
        jwks_file: String::new(),
    };
    let section = CdsHooksSection {
        base_url: base.to_owned(),
        algorithms: algorithms(client),
        clock_skew: Duration::from_secs(u64::from(client.clock_tolerance_seconds)),
        clients: BTreeMap::from([(String::from("client"), entry)]),
        ..CdsHooksSection::default()
    };
    CdsHooks::new(&section)
}

/// The replay store every replica shares: the store's `cds_jti` table.
#[derive(Debug, Clone)]
pub struct StoreReplay {
    /// The store, as the application role.
    store: Store,
}

impl StoreReplay {
    /// Returns the replay store over `store`.
    #[must_use]
    pub const fn new(store: Store) -> Self {
        Self { store }
    }
}

impl ReplayStore for StoreReplay {
    fn first_use<'a>(
        &'a self,
        proof: &'a ProofId,
        until: SystemTime,
    ) -> Pin<Box<dyn Future<Output = Result<bool, ReplayStoreError>> + Send + 'a>> {
        Box::pin(async move {
            let since = until
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(ReplayStoreError::new)?;
            let micros = i64::try_from(since.as_micros()).map_err(ReplayStoreError::new)?;
            ferrotask_store::replay::first_use(self.store.pool(), proof.as_str(), micros)
                .await
                .map_err(ReplayStoreError::new)
        })
    }
}
