// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `serve`: the store's pool as the application role, the readiness
//! registry, and the family's stack around the routes, served until the
//! process is asked to stop and drained within its bound.
//!
//! The API routes join with their own issues; until then the stack serves
//! the health routes under `{base}`. No specification governs this: our own
//! design.

use ferrotask_store::journal::replay::Keyring;
use std::sync::Arc;

use axum::Router;
use ferrohealth_health::lifecycle::Lifecycle;
use ferrohealth_health::registry::Registry;
use ferrohealth_server::build_info::BuildInfo;
use ferrohealth_server::health::Health;
use ferrohealth_server::section::ServerSection;
use ferrohealth_server::serve::{ServeError as StackError, run, shutdown_signal};
use ferrohealth_server::stack::{self, StackPolicy};
use ferrohealth_telemetry::request_log::RequestLog;
use ferrohealth_telemetry::telemetry::Telemetry;
use ferrotask_cdr::adapter::Config as CdrConfig;
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_store::journal::JournalSigner;
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::sink::Sink;
use ferrotask_store::store::Store;
use tokio::net::TcpListener;

use crate::METER;
use crate::change::LaneHealth;
use crate::config::Settings;
use crate::config::auth::AuthSettings;
use crate::config::credentials::{CredentialsSettings, PrivacyCdr};
use crate::declaration::{CdrDeclaration, DeclarationIndicator};
use crate::indicator::{
    AssuranceIndicator, CdrIndicator, FeedGapIndicator, PollScopeIndicator, SettingsIndicator,
    SnapshotIndicator, StoreIndicator, facts,
};
use crate::journal::Lane;
use crate::scheduler::{Scheduler, Service, TICK};
use crate::settings::snapshot::SettingsCache;
use crate::usage_report::Reported;

/// A failure to serve.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ServeError {
    /// The listener could not be bound.
    #[error("the listener could not be bound")]
    Bind(#[source] std::io::Error),
    /// The TLS files could not be read or serving failed.
    #[error("serving failed")]
    Serve(#[source] StackError),
    /// An authorization server of `[auth]` is refused.
    #[error("the resource server could not be set up")]
    Smart(#[source] crate::smart::SmartError),
}

/// The readiness indicators of `serve`: the store, the settings in `cache`,
/// the value snapshots, the CDR's location, the poller's granted scope, the
/// background reads' assurance and the CDR's declaration A2b needs.
fn indicators(
    store: &Store,
    cache: &Arc<SettingsCache>,
    health: LaneHealth,
    declaration: CdrDeclaration,
) -> Registry {
    Registry::default()
        .and(Arc::new(StoreIndicator::new(store.clone())))
        .and(Arc::new(SettingsIndicator::new(Arc::clone(cache))))
        .and(Arc::new(SnapshotIndicator::new(Arc::clone(cache))))
        .and(Arc::new(CdrIndicator::new(Arc::clone(cache))))
        .and(Arc::new(PollScopeIndicator::new(health.narrowed)))
        .and(Arc::new(AssuranceIndicator::new(health.refusal)))
        .and(Arc::new(FeedGapIndicator::new(health.gaps)))
        .and(Arc::new(DeclarationIndicator::new(
            declaration,
            Arc::clone(cache),
        )))
}

/// The lanes under the service identity: the change lane and the
/// declaration reader, with what they report.
struct Background {
    health: LaneHealth,
    declaration: CdrDeclaration,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Background {
    /// Starts both lanes under `identity`, when one is configured.
    fn start(
        store: &Store,
        cache: &Arc<SettingsCache>,
        lane: &Arc<Lane>,
        identity: Option<PrivacyCdr>,
        lookup: Arc<LookupKeys>,
        stop: &tokio::sync::watch::Sender<bool>,
    ) -> Self {
        let health = LaneHealth::default();
        let declaration = CdrDeclaration::default();
        let declared = identity.as_ref().and_then(|identity| {
            crate::declaration::start(identity, cache, declaration.clone(), stop.subscribe())
        });
        let changes = crate::change::start(
            store,
            cache,
            lane,
            identity,
            lookup,
            health.clone(),
            stop.subscribe(),
        );
        Self {
            health,
            declaration,
            tasks: declared.into_iter().chain(changes).collect(),
        }
    }

    /// Stops both lanes.
    fn abort(&self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Starts the lanes that open subject keys under the service identity, the
/// recovery lane first and then the commit lane, each with its name, in the
/// order `serve` finishes them.
fn cdr_lanes(
    store: &Store,
    cache: &Arc<SettingsCache>,
    credentials: &CredentialsSettings,
    kek: Option<Arc<Kek>>,
    journal: (Arc<Lane>, Arc<Keyring>),
    stop: &tokio::sync::watch::Sender<bool>,
) -> Vec<(tokio::task::JoinHandle<()>, &'static str)> {
    let recovering = crate::recovery::start(
        store,
        cache,
        credentials,
        kek.clone(),
        journal,
        stop.subscribe(),
    );
    let commits = crate::commit::start(store, cache, credentials, kek, stop.subscribe());
    [
        recovering.map(|task| (task, "the recovery lane")),
        commits.map(|task| (task, "the commit lane")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Starts the scheduler, which applies each fired timer through the store
/// under the service identity of `credentials`, opening sealed records
/// under `kek`.
fn scheduler(
    store: &Store,
    cache: &Arc<SettingsCache>,
    lane: &Arc<Lane>,
    kek: Option<Arc<Kek>>,
    credentials: &CredentialsSettings,
    stop: &tokio::sync::watch::Sender<bool>,
) -> tokio::task::JoinHandle<()> {
    let service = credentials
        .service_cdr
        .as_ref()
        .and_then(|identity| service(identity, cache));
    let scheduler = Scheduler::applying(
        store.clone(),
        Arc::clone(cache),
        Arc::clone(lane),
        kek,
        service,
    );
    tokio::spawn(scheduler.run(stop.subscribe()))
}

/// The service identity `identity` as the scheduler acts under it, with
/// its CDR port; `None`, logged, when its token source or client does not
/// build, so every timer stays due.
fn service(identity: &PrivacyCdr, cache: &Arc<SettingsCache>) -> Option<Service> {
    let token = match ServiceToken::new(identity.grant.clone()) {
        Ok(token) => token,
        Err(error) => {
            tracing::error!(error = %error, "the scheduler's service identity does not build; no timer fires");
            return None;
        }
    };
    let config = CdrConfig::new((*identity.tls).clone());
    match ServiceCdr::new(&config, crate::cdr::location(Arc::clone(cache)), token) {
        Ok(cdr) => Some(Service::new(identity.grant.client_id.clone(), cdr)),
        Err(error) => {
            tracing::error!(error = %error, "the scheduler's service identity does not build; no timer fires");
            None
        }
    }
}

/// Returns the product's routes, `api`, behind the guard of the resource
/// server `auth` describes, its roles read from `cache`, under `base`.
fn product(
    api: Router,
    auth: &AuthSettings,
    cache: &Arc<SettingsCache>,
    base: &str,
) -> Result<Router, ServeError> {
    let smart = crate::smart::Smart::new(auth).map_err(ServeError::Smart)?;
    let roles: Arc<dyn crate::smart::guard::Roster> = cache.clone();
    // NOTE: docs/architecture.md section 11.5: every REST API route is held by the guard.
    Ok(crate::smart::guard::guard(api, &smart, roles, base))
}

/// The REST API's routes under `/api/v1`, when the service identity, the
/// token exchange of a person's CDR calls and the key-encryption key are
/// configured; none otherwise, logged, since no operation can then read a
/// patient's record for its caller (sections 9.5 and 11.1).
fn rest_api(parts: RestApi<'_>) -> Router {
    let (Some(identity), Some(onward), Some(kek)) = (parts.identity, parts.onward, parts.kek)
    else {
        tracing::warn!(
            "the REST API is not served: it needs [credentials.service_cdr], [credentials.onward] and [keys] kek"
        );
        return Router::new();
    };
    let Some(service) = service(identity, parts.cache) else {
        return Router::new();
    };
    let admit = crate::api::onward::Onward::new(
        crate::cdr::onward(onward, Arc::clone(parts.cache)),
        service.clone(),
    );
    let api = crate::api::Api::new(
        Arc::new(admit),
        parts.store.clone(),
        Arc::clone(parts.cache),
        Arc::clone(parts.lane),
        service,
        crate::api::Keys {
            kek,
            lookup: parts.lookup,
        },
    );
    Router::new().nest(crate::api::BASE, crate::api::routes().router(api))
}

/// What the REST API is built from.
struct RestApi<'a> {
    store: &'a Store,
    cache: &'a Arc<SettingsCache>,
    lane: &'a Arc<Lane>,
    identity: Option<&'a PrivacyCdr>,
    onward: Option<crate::config::credentials::OnwardCdr>,
    kek: Option<Arc<Kek>>,
    lookup: Arc<LookupKeys>,
}

/// Binds the listener of `server` and logs where it serves.
async fn bind(server: &ServerSection) -> Result<TcpListener, ServeError> {
    let listener = TcpListener::bind(server.listen)
        .await
        .map_err(ServeError::Bind)?;
    tracing::info!(
        listen = %listener.local_addr().map_err(ServeError::Bind)?,
        base_path = server.base_path.as_str(),
        version = env!("CARGO_PKG_VERSION"),
        "ferrotask serving"
    );
    Ok(listener)
}

/// The stack's policy: the request log by route template, with its metrics
/// and the usage report's window fed from it.
fn policy(
    telemetry: &Telemetry,
    section: &ferrohealth_telemetry::section::TelemetrySection,
    window: &Arc<ferrohealth_usage_report::window::Window>,
) -> StackPolicy {
    let meter = telemetry.meter(METER);
    StackPolicy {
        request_log: RequestLog::new(&section.logged_query_parameters)
            .with_metrics(&meter)
            .with_recorder(window.clone()),
        meter: Some(meter),
        ..StackPolicy::default()
    }
}

/// Waits for `task`, named `what`, to finish its work in hand within
/// `bound`, and aborts it with a warning past the bound.
async fn finish(task: tokio::task::JoinHandle<()>, bound: std::time::Duration, what: &str) {
    let abort = task.abort_handle();
    if tokio::time::timeout(bound, task).await.is_err() {
        tracing::warn!(
            task = what,
            "a task did not finish its work within the shutdown bound"
        );
        abort.abort();
    }
}

/// Serves `settings` until `SIGTERM` or `SIGINT`, then withdraws readiness
/// and finishes the requests in flight within `server.shutdown_timeout`.
///
/// Beside it the journal lane signs with `journal` and publishes to `sink`
/// after each commit and on every publish interval (section 8.5), the
/// recovery lane replays a restore's journal window against `keyring`, the
/// three roles' journal certificates (section 25.1, step 2), and the
/// scheduler ticks: it rereads the settings, runs the journal check and
/// fires due timers, and on shutdown finishes the firing in hand within
/// `server.shutdown_timeout`. With `[credentials.service_cdr]` the change
/// lane reads the CDR's change feed as the reader the `cdr` runtime setting
/// names (section 9.3), and with a key-encryption key beside it the commit
/// lane attempts the engine's due commit points (sections 9.4 and 25.8).
///
/// The store's pool opens no session until readiness asks, so the server
/// starts while its database is down and reports it not ready.
///
/// # Errors
///
/// Returns [`ServeError::Bind`] when the listener cannot be bound and
/// [`ServeError::Serve`] when its TLS cannot be set up or serving fails,
/// and [`ServeError::Smart`] when an authorization server is refused.
pub async fn serve(
    settings: Settings,
    journal: Arc<dyn JournalSigner>,
    keyring: Box<Keyring>,
    sink: Sink,
    telemetry: Arc<Telemetry>,
) -> Result<(), ServeError> {
    let Settings {
        profile,
        server,
        telemetry: section,
        store,
        usage_report,
        credentials,
        keys,
        auth,
        ..
    } = settings;
    let started = std::time::Instant::now();
    let window = Arc::new(crate::usage_report::window());
    let store = Store::lazy(&store.application, store.pool_size);
    let cache = SettingsCache::new(store.clone());
    let follower = tokio::spawn(Arc::clone(&cache).follow(TICK));
    let lane = Lane::new(store.clone(), sink, journal);
    let publisher = tokio::spawn(Arc::clone(&lane).follow(Arc::clone(&cache)));
    let stop = tokio::sync::watch::Sender::new(false);
    let scheduler = scheduler(&store, &cache, &lane, keys.kek.clone(), &credentials, &stop);
    let journal = (Arc::clone(&lane), Arc::from(keyring));
    let cdr_lanes = cdr_lanes(
        &store,
        &cache,
        &credentials,
        keys.kek.clone(),
        journal,
        &stop,
    );
    let lookup = Arc::new(keys.lookup);
    let routes = rest_api(RestApi {
        store: &store,
        cache: &cache,
        lane: &lane,
        identity: credentials.service_cdr.as_ref(),
        onward: credentials.onward,
        kek: keys.kek,
        lookup: Arc::clone(&lookup),
    });
    let background = Background::start(
        &store,
        &cache,
        &lane,
        credentials.service_cdr,
        lookup,
        &stop,
    );
    let registry = indicators(
        &store,
        &cache,
        background.health.clone(),
        background.declaration.clone(),
    );
    let lifecycle = Lifecycle::default();
    let policy = policy(&telemetry, &section, &window);
    let reported = Reported::new(
        profile,
        registry.clone(),
        lifecycle.clone(),
        Arc::clone(&window),
    );
    let api = product(routes, &auth, &cache, server.base_path.as_str())?;
    let app = stack::app(
        api,
        Health::new(registry, lifecycle.clone()).with_info(
            BuildInfo::new("ferrotask", env!("CARGO_PKG_VERSION")),
            facts(Arc::clone(&cache)),
        ),
        &server,
        policy,
    );
    let listener = bind(&server).await?;
    let ci = ferrohealth_usage_report::section::ci_of(|name| std::env::var(name).ok());
    let report = crate::usage_report::start(&usage_report, reported, started, ci).await;
    let draining = lifecycle.clone();
    let shutdown_timeout = server.shutdown_timeout.get();
    let signal = async move {
        shutdown_signal().await;
        draining.drain();
        let _sent = stop.send(true);
    };
    let served = run(listener, app, &server, lifecycle, signal)
        .await
        .map(|_drained| ())
        .map_err(ServeError::Serve);
    finish(scheduler, shutdown_timeout, "the scheduler").await;
    // NOTE: docs/architecture.md section 9.4: an attempt cut off rolls its claim back, and the next claim asks the CDR for the key first.
    for (task, what) in cdr_lanes {
        finish(task, shutdown_timeout, what).await;
    }
    for task in [follower, publisher].into_iter().chain(report) {
        task.abort();
    }
    background.abort();
    store.close().await;
    served
}
