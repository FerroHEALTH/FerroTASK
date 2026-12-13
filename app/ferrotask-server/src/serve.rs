// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `serve`: the store's pool as the application role, the readiness
//! registry, and the family's stack around the routes, served until the
//! process is asked to stop and drained within its bound.
//!
//! The API routes join with their own issues; the stack serves the health
//! routes and the callback endpoint under `{base}`. No specification
//! governs this: our own design.

use ferrotask_store::journal::replay::Keyring;
use ferrotask_store::subject;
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
use ferrotask_cdr::adapter::{Config as CdrConfig, ItsRestCdr};
use ferrotask_cdr::credentials::{ServiceCdr, ServiceToken};
use ferrotask_store::journal::JournalSigner;
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::sink::Sink;
use ferrotask_store::store::Store;
use tokio::net::TcpListener;

use crate::METER;
use crate::audit::cdr::{Recorded, Recorder};
use crate::audit::{AccessLog, Recording};
use crate::callback::{Callbacks, Identity};
use crate::change::LaneHealth;
use crate::config::Settings;
use crate::config::audit::AuditSettings;
use crate::config::auth::AuthSettings;
use crate::config::credentials::{CredentialsSettings, PrivacyCdr};
use crate::declaration::{CdrDeclaration, DeclarationIndicator};
use crate::indicator::{
    AssuranceIndicator, CdrIndicator, FeedGapIndicator, PollScopeIndicator, SettingsIndicator,
    SnapshotIndicator, StoreIndicator, facts,
};
use crate::journal::Lane;
use crate::priority::Priorities;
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
    /// The access record lane could not open.
    #[error("the access record lane could not open")]
    Audit(#[source] crate::audit::OpenError),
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
    /// Starts both lanes under the service identity of `acting`, when one
    /// is configured, the change lane recording in its access log.
    fn start(
        store: &Store,
        cache: &Arc<SettingsCache>,
        lane: &Arc<Lane>,
        Acting {
            credentials,
            access,
            declaration,
            ..
        }: Acting<'_>,
        (lookup, kek): (Arc<LookupKeys>, Option<Arc<Kek>>),
        stop: &tokio::sync::watch::Sender<bool>,
    ) -> Self {
        let declaration = declaration.clone();
        let identity = credentials.service_cdr.clone();
        let health = LaneHealth::default();
        let declared = identity.as_ref().and_then(|identity| {
            crate::declaration::start(identity, cache, declaration.clone(), stop.subscribe())
        });
        let changes = crate::change::start(
            store,
            cache,
            lane,
            identity.zip(access.cloned()),
            (lookup, kek),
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

/// The CDR identities, the access log their calls are recorded in
/// (`docs/architecture.md` section 11.5), and the replica's view of the
/// CDR's declaration.
#[derive(Clone, Copy)]
struct Acting<'a> {
    credentials: &'a CredentialsSettings,
    access: Option<&'a AccessLog>,
    declaration: &'a CdrDeclaration,
    /// The keys a `published` decision module's signature verifies under.
    module_trust: &'a ferrotask_cds::trust::Keyring,
    /// `[auth] public_url`, under which a dispatch names its callback.
    public_url: Option<&'a str>,
}

/// Starts the lanes that open subject keys under the service identity, the
/// recovery lane first and then the commit lane, and the lane that makes
/// due dispatches through `subjects` and delivers owed cancellations, naming
/// callbacks under `public_url`, each with its name, in the order `serve`
/// finishes them.
fn cdr_lanes(
    store: &Store,
    cache: &Arc<SettingsCache>,
    acting: Acting<'_>,
    subjects: Option<subject::Keyring>,
    journal: (Arc<Lane>, Arc<Keyring>),
    stop: &tokio::sync::watch::Sender<bool>,
) -> Vec<(tokio::task::JoinHandle<()>, &'static str)> {
    let kek = subjects.as_ref().map(|keyring| Arc::clone(keyring.kek()));
    let Acting {
        credentials,
        access,
        declaration,
        public_url,
        ..
    } = acting;
    let recovering = crate::recovery::start(
        store,
        cache,
        credentials,
        kek.clone(),
        journal,
        access.cloned(),
        stop.subscribe(),
    );
    let kek_for_deliveries = kek.clone();
    let commits = crate::commit::start(
        store,
        cache,
        (credentials, declaration),
        kek,
        access.cloned(),
        stop.subscribe(),
    );
    let deliveries = crate::subscription::start(
        store,
        credentials.outbound.as_deref(),
        kek_for_deliveries,
        stop.subscribe(),
    );
    let dispatcher = identity(
        cache,
        acting,
        "the dispatch lane's identity does not build; no task is dispatched",
    );
    let cancellations = crate::dispatch::start(
        (store, cache),
        &credentials.systems,
        (dispatcher, subjects),
        public_url,
        stop.subscribe(),
    );
    [
        recovering.map(|task| (task, "the recovery lane")),
        commits.map(|task| (task, "the commit lane")),
        cancellations.map(|task| (task, "the dispatch and cancellation lane")),
        deliveries.map(|task| (task, "the subscription delivery lane")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Starts the scheduler, which applies each fired timer through the store
/// under the service identity of `credentials`, opening sealed records
/// through `keyring`, and reverts each A2b priority whose authorisation ended,
/// reading the CDR's declaration from `acting`.
fn scheduler(
    store: &Store,
    cache: &Arc<SettingsCache>,
    lane: &Arc<Lane>,
    keyring: Option<subject::Keyring>,
    Acting {
        credentials,
        access,
        declaration,
        module_trust,
        ..
    }: Acting<'_>,
    stop: &tokio::sync::watch::Sender<bool>,
) -> tokio::task::JoinHandle<()> {
    let kek = keyring.as_ref().map(|keyring| Arc::clone(keyring.kek()));
    let service = credentials
        .service_cdr
        .as_ref()
        .zip(access)
        .and_then(|(identity, access)| service(identity, cache, access));
    let priorities = credentials
        .service_cdr
        .as_ref()
        .zip(kek.as_ref())
        .map(|(identity, kek)| {
            Priorities::new(
                store.clone(),
                Arc::clone(kek),
                &identity.grant.client_id,
                declaration.clone(),
            )
        });
    // NOTE: docs/architecture.md section 11.3: A2b outputs are evaluated only on inputs read under the service identity.
    let reevaluator = credentials
        .service_cdr
        .as_ref()
        .zip(access)
        .and_then(|(identity, access)| self::service(identity, cache, access))
        .zip(kek.as_ref().zip(priorities.clone()))
        .map(|(own, (kek, priorities))| {
            crate::reevaluate::Reevaluator::new(crate::reevaluate::Parts {
                store: store.clone(),
                settings: Arc::clone(cache),
                catalog: Arc::new(crate::hooks::catalog::StoreCatalog::new(
                    store.clone(),
                    module_trust.clone(),
                )),
                cdr: own.cdr().clone(),
                client_id: own.client_id().to_owned(),
                kek: Arc::clone(kek),
                priorities,
                tzdb_version: jiff_tzdb::VERSION.to_owned(),
            })
        });
    let rereader = service.as_ref().zip(kek.as_ref()).map(|(own, kek)| {
        crate::watch::rereads::Rereader::new(
            store.clone(),
            own.cdr().clone(),
            own.client_id().to_owned(),
            Arc::clone(kek),
        )
    });
    let scheduler = Scheduler::applying(
        store.clone(),
        Arc::clone(cache),
        Arc::clone(lane),
        keyring,
        service,
    );
    let scheduler = match rereader {
        Some(rereader) => scheduler.with_rereads(rereader),
        None => scheduler,
    };
    let scheduler = match priorities {
        Some(priorities) => scheduler.with_priorities(priorities),
        None => scheduler,
    };
    let scheduler = match reevaluator {
        Some(reevaluator) => scheduler.with_reevaluation(reevaluator),
        None => scheduler,
    };
    tokio::spawn(scheduler.run(stop.subscribe()))
}

/// The service identity `identity` as the scheduler acts under it, with
/// its CDR port recording in `access`; `None`, logged, when its token
/// source or client does not build, so every timer stays due.
fn service(
    identity: &PrivacyCdr,
    cache: &Arc<SettingsCache>,
    access: &AccessLog,
) -> Option<Service> {
    service_cdr(
        identity,
        cache,
        "the scheduler's service identity does not build; no timer fires",
    )
    .map(|cdr| {
        Service::new(
            identity.grant.client_id.clone(),
            cdr,
            &recorder(identity, cache, access),
        )
    })
}

/// The recorder of the service identity `identity`'s calls that reach
/// patient data, into `access` (section 11.5).
fn recorder(identity: &PrivacyCdr, cache: &Arc<SettingsCache>, access: &AccessLog) -> Recorder {
    Recorder::new(
        access.clone(),
        crate::audit::system(&identity.grant.client_id),
        crate::cdr::location(Arc::clone(cache)),
    )
}

/// The CDR port acting for the service identity `identity`; `None`, logged
/// as `refusal`, when its token source or client does not build.
fn service_cdr(
    identity: &PrivacyCdr,
    cache: &Arc<SettingsCache>,
    refusal: &'static str,
) -> Option<ServiceCdr> {
    let token = match ServiceToken::new(identity.grant.clone()) {
        Ok(token) => token,
        Err(error) => {
            tracing::error!(error = %error, "{refusal}");
            return None;
        }
    };
    let config = CdrConfig::new((*identity.tls).clone());
    match ServiceCdr::new(&config, crate::cdr::location(Arc::clone(cache)), token) {
        Ok(cdr) => Some(cdr),
        Err(error) => {
            tracing::error!(error = %error, "{refusal}");
            None
        }
    }
}

/// The callback service over `store`, acting as the service identity
/// `acting` names with its calls recorded, and opening sealed records
/// through `keyring`; without a service identity every callback is refused as
/// unavailable.
fn callbacks(
    store: &Store,
    cache: &Arc<SettingsCache>,
    keyring: Option<subject::Keyring>,
    acting: Acting<'_>,
) -> Arc<Callbacks<Recorded<ItsRestCdr>>> {
    let service = identity(
        cache,
        acting,
        "the callback service's identity does not build; every callback is refused",
    );
    Arc::new(Callbacks::new(
        store.clone(),
        Arc::clone(cache),
        keyring,
        service,
    ))
}

/// The service identity `acting` names, with its CDR calls recorded;
/// `None`, logged as `refusal`, when none is configured or it does not
/// build.
fn identity(
    cache: &Arc<SettingsCache>,
    acting: Acting<'_>,
    refusal: &'static str,
) -> Option<Identity<Recorded<ItsRestCdr>>> {
    acting
        .credentials
        .service_cdr
        .as_ref()
        .zip(acting.access)
        .and_then(|(identity, access)| {
            service_cdr(identity, cache, refusal).map(|cdr| Identity {
                client_id: identity.grant.client_id.clone(),
                cdr: recorder(identity, cache, access).wrap(cdr.into_cdr()),
            })
        })
}

/// The opened access record lane, its forwarder and its log, when `audit`
/// names one.
type Opened = (
    Option<Recording>,
    Option<tokio::task::JoinHandle<()>>,
    Option<AccessLog>,
);

/// Opens the access record lane `audit` names and starts its forwarder.
///
/// # Errors
///
/// Returns [`ServeError::Audit`] when the lane does not open.
fn recording(audit: Option<&AuditSettings>) -> Result<Opened, ServeError> {
    // NOTE: docs/architecture.md section 11.5; config::Config::resolve refuses a CDR identity
    // without [audit], so every lane that reaches patient data has the log.
    let recording = audit
        .map(Recording::open)
        .transpose()
        .map_err(ServeError::Audit)?;
    let forwarding = recording.as_ref().map(Recording::spawn);
    let access = recording.as_ref().map(|recording| recording.log().clone());
    Ok((recording, forwarding, access))
}

/// Stops the access record lane's forwarder within `bound`; a record not
/// yet delivered stays in the spool for the next start.
async fn stop_recording(
    recording: Option<&Recording>,
    forwarding: Option<tokio::task::JoinHandle<()>>,
    bound: std::time::Duration,
) {
    if let Some(recording) = recording {
        recording.stop();
    }
    if let Some(forwarding) = forwarding {
        finish(forwarding, bound, "the access record forwarder").await;
    }
}

/// What the REST API honours for a caller: `patient/` grants of the issuer
/// the token exchange of `acting` serves, and the systems `cache` names.
fn honours(acting: Acting<'_>, cache: &Arc<SettingsCache>) -> crate::smart::honours::Honours {
    crate::smart::honours::Honours::new(
        acting
            .credentials
            .onward
            .as_ref()
            .map(|onward| onward.issuer.clone()),
        Some(Arc::clone(cache)),
    )
}

/// Returns the product's routes, `api` and the callback endpoint over
/// `callbacks`, behind the guard of the resource server `auth` describes,
/// its roles read from `cache` and its grants honoured as `acting` says,
/// under `base`.
fn product(
    api: Router,
    auth: &AuthSettings,
    acting: Acting<'_>,
    cache: &Arc<SettingsCache>,
    base: &ferrohealth_server::section::BasePath,
    callbacks: Arc<Callbacks<Recorded<ItsRestCdr>>>,
) -> Result<Router, ServeError> {
    let smart = crate::smart::Smart::new(auth)
        .map_err(ServeError::Smart)?
        .with_honours(honours(acting, cache));
    let roles: Arc<dyn crate::smart::guard::Roster> = cache.clone();
    let limiter = crate::limits::Limiter::new(cache.clone());
    // NOTE: docs/architecture.md section 25.6: every evaluation route is held to its client's bound inside the guard.
    let routes =
        api.merge(crate::callback::routes(callbacks))
            .layer(axum::middleware::from_fn_with_state(
                limiter,
                crate::limits::evaluations,
            ));
    // NOTE: docs/architecture.md section 11.5: every REST API route is held by the guard.
    Ok(crate::smart::guard::guard(
        routes,
        &smart,
        roles,
        base.as_str(),
    ))
}

/// The REST API's routes under `/ferrotask/rest/openehr/v1`, when the service identity, the
/// token exchange of a person's CDR calls, the access record lane and the
/// key-encryption key are configured; none otherwise, logged, since no
/// operation can then read a patient's record for its caller (sections
/// 9.5, 11.1 and 11.5).
fn rest_api(parts: &RestApi<'_>) -> Router {
    let credentials = parts.acting.credentials;
    let (Some(identity), Some(onward), Some(access), Some(kek)) = (
        credentials.service_cdr.as_ref(),
        credentials.onward.as_ref(),
        parts.acting.access,
        parts.kek.clone(),
    ) else {
        tracing::warn!(
            "the REST API is not served: it needs [credentials.service_cdr], [credentials.onward], [audit] and [keys] kek"
        );
        return Router::new();
    };
    let Some(service) = service(identity, parts.cache, access) else {
        return Router::new();
    };
    let built = ServiceToken::new(identity.grant.clone())
        .ok()
        .and_then(|token| {
            let config = CdrConfig::new((*identity.tls).clone());
            ServiceCdr::new(
                &config,
                crate::cdr::location(Arc::clone(parts.cache)),
                token,
            )
            .ok()
        });
    let Some(base) = built else {
        tracing::error!("the REST API's CDR client does not build; the REST API is not served");
        return Router::new();
    };
    let onward = crate::cdr::onward(onward, Arc::clone(parts.cache));
    let admit = crate::api::onward::Onward::new(
        onward.clone(),
        base.into_cdr(),
        access.clone(),
        crate::cdr::location(Arc::clone(parts.cache)),
        honours(parts.acting, parts.cache),
    );
    let held_cdr = service.cdr().clone();
    let api = crate::api::Api::new(
        Arc::new(admit),
        parts.store.clone(),
        Arc::clone(parts.cache),
        Arc::clone(parts.lane),
        service,
        crate::api::Keys {
            kek: Arc::clone(&kek),
            lookup: Arc::clone(&parts.lookup),
        },
    )
    .with_operations(operations(
        parts,
        (identity, &kek),
        (access, onward),
        held_cdr,
    ))
    .with_priorities(Priorities::new(
        parts.store.clone(),
        Arc::clone(&kek),
        &identity.grant.client_id,
        parts.acting.declaration.clone(),
    ))
    .with_module_trust(parts.acting.module_trust.clone());
    // NOTE: docs/architecture.md section 11.1: a subscription is taken only where the delivery lane runs.
    let api = if parts.acting.credentials.outbound.is_some() {
        api.with_subscriptions()
    } else {
        api
    };
    Router::new().nest(crate::api::BASE, crate::api::routes().router(api))
}

/// The services the settings and halt routes take their steps through,
/// each step audited in `access`; a halt reverts each A2b priority it ends
/// under the service identity `identity`, and a held point is decided
/// through `cdr` acting for it.
fn operations(
    parts: &RestApi<'_>,
    (identity, kek): (&PrivacyCdr, &Arc<Kek>),
    (access, onward): (&AccessLog, ferrotask_cdr::onward::CdrOnward),
    cdr: Recorded<ItsRestCdr>,
) -> crate::api::Operations {
    let priorities = Priorities::new(
        parts.store.clone(),
        Arc::clone(kek),
        &identity.grant.client_id,
        parts.acting.declaration.clone(),
    );
    crate::api::Operations {
        settings: crate::settings::service::SettingsService::new(
            parts.store.clone(),
            Arc::clone(parts.lane),
            parts.administrator_claim.clone().unwrap_or_default(),
            parts.acting.declaration.clone(),
            access.clone(),
        ),
        halts: crate::halt::HaltService::new(
            parts.store.clone(),
            Arc::clone(parts.lane),
            access.clone(),
        )
        .with_priorities(priorities),
        held: crate::commit::HeldPoints::new(
            parts.store.clone(),
            Arc::clone(parts.lane),
            cdr,
            Arc::clone(kek),
        ),
        mappings: crate::user_mapping::UserMappings::new(
            parts.store.clone(),
            Arc::clone(parts.lane),
            Some(onward),
        ),
        contests: crate::contest::Contests::new(
            parts.store.clone(),
            Arc::clone(kek),
            Arc::clone(parts.lane),
            access.clone(),
            &identity.grant.client_id,
        ),
    }
}

/// The CDS Service's routes over the store, the settings and the journal
/// lane, the CDR identities of `acting`, the key-encryption key and the
/// keys a published module's signature verifies under
/// (`docs/architecture.md` section 11.2).
fn cds_service(
    auth: &AuthSettings,
    (store, cache, lane): (&Store, &Arc<SettingsCache>, &Arc<Lane>),
    acting: Acting<'_>,
    kek: Option<&Arc<Kek>>,
    lookup: &Arc<LookupKeys>,
) -> Router {
    crate::hooks::routes(crate::hooks::Wiring {
        public_url: auth.public_url.as_deref(),
        store,
        settings: cache,
        lane,
        credentials: acting.credentials,
        access: acting.access,
        kek,
        lookup,
        module_trust: acting.module_trust,
    })
}

/// What the REST API is built from.
struct RestApi<'a> {
    store: &'a Store,
    cache: &'a Arc<SettingsCache>,
    lane: &'a Arc<Lane>,
    acting: Acting<'a>,
    kek: Option<Arc<Kek>>,
    lookup: Arc<LookupKeys>,
    administrator_claim: Option<String>,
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

/// Lets each of `lanes` finish within `bound`, the scheduler first.
async fn finish_lanes(
    lanes: Vec<(tokio::task::JoinHandle<()>, &'static str)>,
    bound: std::time::Duration,
) {
    // NOTE: docs/architecture.md section 9.4: an attempt cut off rolls its claim back, and the next claim asks the CDR for the key first.
    for (task, what) in lanes {
        finish(task, bound, what).await;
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
        audit,
        auth,
        ..
    } = settings;
    let (recording, forwarding, access) = recording(audit.as_deref())?;
    let started = std::time::Instant::now();
    let window = Arc::new(crate::usage_report::window());
    let store = Store::lazy(&store.application, store.pool_size);
    let cache = SettingsCache::new(store.clone());
    let follower = tokio::spawn(Arc::clone(&cache).follow(TICK));
    let lane = Lane::new(store.clone(), sink, journal);
    let publisher = tokio::spawn(Arc::clone(&lane).follow(Arc::clone(&cache)));
    let stop = tokio::sync::watch::Sender::new(false);
    let acting = Acting {
        credentials: &credentials,
        access: access.as_ref(),
        declaration: &CdrDeclaration::default(),
        module_trust: &keys.module_trust,
        public_url: auth.public_url.as_deref(),
    };
    let lookup = Arc::new(keys.lookup);
    let subjects = subject::Keyring::of(store.pool(), keys.kek.as_ref(), &lookup);
    let scheduler = scheduler(&store, &cache, &lane, subjects.clone(), acting, &stop);
    let callbacks = callbacks(&store, &cache, subjects.clone(), acting);
    let journal = (Arc::clone(&lane), Arc::from(keyring));
    let cdr_lanes = cdr_lanes(&store, &cache, acting, subjects, journal, &stop);
    let hooks = cds_service(
        &auth,
        (&store, &cache, &lane),
        acting,
        keys.kek.as_ref(),
        &lookup,
    );
    let routes = rest_api(&RestApi {
        store: &store,
        cache: &cache,
        lane: &lane,
        acting,
        kek: keys.kek.clone(),
        lookup: Arc::clone(&lookup),
        administrator_claim: auth.administrator_claim.clone(),
    });
    let background = Background::start(&store, &cache, &lane, acting, (lookup, keys.kek), &stop);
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
    // NOTE: docs/architecture.md section 11.2: the CDS Service's routes check the CDS client's JWT, never a SMART token.
    let api = product(routes, &auth, acting, &cache, &server.base_path, callbacks)?.merge(hooks);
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
    let lanes = std::iter::once((scheduler, "the scheduler")).chain(cdr_lanes);
    finish_lanes(lanes.collect(), shutdown_timeout).await;
    for task in [follower, publisher].into_iter().chain(report) {
        task.abort();
    }
    stop_recording(recording.as_ref(), forwarding, shutdown_timeout).await;
    background.abort();
    store.close().await;
    served
}
