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

use ferrohealth_health::lifecycle::Lifecycle;
use ferrohealth_health::registry::Registry;
use ferrohealth_server::build_info::BuildInfo;
use ferrohealth_server::health::Health;
use ferrohealth_server::section::ServerSection;
use ferrohealth_server::serve::{self, run, shutdown_signal};
use ferrohealth_server::stack::{self, StackPolicy};
use ferrohealth_telemetry::request_log::RequestLog;
use ferrohealth_telemetry::telemetry::Telemetry;
use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cdr::credentials::ServiceCdr;
use ferrotask_store::journal::JournalSigner;
use ferrotask_store::seal::{Kek, LookupKeys};
use ferrotask_store::sink::Sink;
use ferrotask_store::store::Store;
use tokio::net::TcpListener;

use crate::METER;
use crate::audit::cdr::{Recorded, Recorder};
use crate::audit::{AccessLog, Recording};
use crate::callback::{Callbacks, Identity};
use crate::change::health::LaneHealth;
use crate::config::Settings;
use crate::config::audit::AuditSettings;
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

mod routes;

use routes::{cds_service, product, rest_api};

/// A failure to serve.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ServeError {
    /// The listener could not be bound.
    #[error("the listener could not be bound")]
    Bind(#[source] std::io::Error),
    /// The TLS files could not be read or serving failed.
    #[error("serving failed")]
    Serve(#[source] serve::ServeError),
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
    artefact_trust: &'a ferrotask_cds::trust::Keyring,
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
        (Arc::clone(&journal.0), journal.1),
        access.cloned(),
        stop.subscribe(),
    );
    let registering = identity(
        (store, cache),
        acting,
        "the registration lane's identity does not build; no stored query is registered at the start",
    )
    .map(|own| {
        tokio::spawn(crate::registration::run(
            store.clone(),
            crate::hooks::catalog::StoreCatalog::new(store.clone(), acting.artefact_trust.clone()),
            Arc::clone(cache),
            own.cdr,
            stop.subscribe(),
        ))
    });
    let kek_for_deliveries = kek.clone();
    let commits = crate::commit::start(
        store,
        cache,
        (credentials, declaration),
        kek,
        (access.cloned(), journal.0),
        stop.subscribe(),
    );
    let deliveries = crate::subscription::start(
        (store, cache),
        credentials.outbound.as_deref(),
        kek_for_deliveries,
        stop.subscribe(),
    );
    let dispatcher = identity(
        (store, cache),
        acting,
        "the dispatch lane's identity does not build; no task is dispatched",
    );
    let cancellations = crate::dispatch::channel((store, cache), &credentials.systems, public_url)
        .map(|channel| {
            crate::dispatch::start(store, channel, (dispatcher, subjects), stop.subscribe())
        });
    [
        registering.map(|task| (task, "the registration lane")),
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
/// through `keyring`, and re-evaluates the marked decision modules,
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
        artefact_trust,
        ..
    }: Acting<'_>,
    stop: &tokio::sync::watch::Sender<bool>,
) -> tokio::task::JoinHandle<()> {
    let kek = keyring.as_ref().map(|keyring| Arc::clone(keyring.kek()));
    let service = credentials
        .service_cdr
        .as_ref()
        .zip(access)
        .and_then(|(identity, access)| service(identity, (store, cache), access));
    // NOTE: docs/architecture.md section 11.3: A2b outputs are evaluated only on inputs read under the service identity.
    let reevaluator = credentials
        .service_cdr
        .as_ref()
        .zip(access)
        .and_then(|(identity, access)| self::service(identity, (store, cache), access))
        .zip(kek.as_ref())
        .map(|(own, kek)| {
            crate::reevaluate::Reevaluator::new(crate::reevaluate::Parts {
                store: store.clone(),
                settings: Arc::clone(cache),
                catalog: Arc::new(crate::hooks::catalog::StoreCatalog::new(
                    store.clone(),
                    artefact_trust.clone(),
                )),
                cdr: own.cdr().clone(),
                client_id: own.client_id().to_owned(),
                kek: Arc::clone(kek),
                authority: crate::authority::Authority::new(declaration.clone()),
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
    let scheduler = Scheduler::applying(store.clone(), Arc::clone(lane), keyring, service);
    let scheduler = match rereader {
        Some(rereader) => scheduler.with_rereads(rereader),
        None => scheduler,
    };
    let scheduler = match reevaluator {
        Some(reevaluator) => scheduler.with_reevaluation(reevaluator),
        None => scheduler,
    };
    tokio::spawn(scheduler.run(Arc::clone(cache), stop.subscribe()))
}

/// The service identity `identity` as the scheduler acts under it, with
/// its CDR port recording in `access`; `None`, logged, when its token
/// source or client does not build, so every timer stays due.
fn service(
    identity: &PrivacyCdr,
    (store, cache): (&Store, &Arc<SettingsCache>),
    access: &AccessLog,
) -> Option<Service> {
    service_cdr(
        identity,
        (store, cache),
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
    (store, cache): (&Store, &Arc<SettingsCache>),
    refusal: &'static str,
) -> Option<ServiceCdr> {
    match crate::cdr::background_cdr(identity, cache, store) {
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
        (store, cache),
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
    (store, cache): (&Store, &Arc<SettingsCache>),
    acting: Acting<'_>,
    refusal: &'static str,
) -> Option<Identity<Recorded<ItsRestCdr>>> {
    acting
        .credentials
        .service_cdr
        .as_ref()
        .zip(acting.access)
        .and_then(|(identity, access)| {
            service_cdr(identity, (store, cache), refusal).map(|cdr| Identity {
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
        let _finished = finish(forwarding, bound, "the access record forwarder").await;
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

/// Returns the CI provider the usage report names a test run by, from the
/// provider's own variables.
#[expect(
    clippy::disallowed_methods,
    reason = "a CI provider's variables name the run, and are no configuration of FerroTASK"
)]
fn ci_run() -> Option<&'static str> {
    ferrohealth_usage_report::section::ci_of(|name| std::env::var(name).ok())
}

/// Binds the listener of `server` and logs where it serves.
///
/// # Errors
///
/// Returns [`ServeError::Bind`] when the address cannot be bound or its
/// bound address cannot be read.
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
            .with_recorder(Arc::<ferrohealth_usage_report::window::Window>::clone(
                window,
            )),
        meter: Some(meter),
        ..StackPolicy::default()
    }
}

/// Lets each lane finish within `bound`: the `scheduler` first, then the
/// `cdr_lanes`, and the journal `publisher` last, each ending the round or
/// pass in hand once the stop is set.
async fn finish_lanes(
    scheduler: tokio::task::JoinHandle<()>,
    cdr_lanes: Vec<(tokio::task::JoinHandle<()>, &'static str)>,
    publisher: tokio::task::JoinHandle<()>,
    bound: std::time::Duration,
) {
    let lanes = std::iter::once((scheduler, "the scheduler"))
        .chain(cdr_lanes)
        .chain(std::iter::once((publisher, "the journal publisher")));
    // NOTE: docs/architecture.md section 9.4: an attempt cut off rolls its claim back, and the next claim asks the CDR for the key first.
    for (task, what) in lanes {
        let _finished = finish(task, bound, what).await;
    }
}

/// Waits for `task`, named `what`, to finish its work in hand within
/// `bound`, and aborts it with a warning past the bound; answers whether it
/// finished by itself.
async fn finish(task: tokio::task::JoinHandle<()>, bound: std::time::Duration, what: &str) -> bool {
    let abort = task.abort_handle();
    if tokio::time::timeout(bound, task).await.is_err() {
        tracing::warn!(
            task = what,
            "a task did not finish its work within the shutdown bound"
        );
        abort.abort();
        return false;
    }
    true
}

/// Waits for `SIGTERM` or `SIGINT`, then withdraws readiness and tells every
/// lane to stop.
async fn stop_at_signal(lifecycle: Lifecycle, stop: tokio::sync::watch::Sender<bool>) {
    shutdown_signal().await;
    lifecycle.drain();
    let _sent = stop.send(true);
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
    keyring: Arc<Keyring>,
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
    let stop = tokio::sync::watch::Sender::new(false);
    let publisher = tokio::spawn(Arc::clone(&lane).follow(
        Arc::clone(&cache),
        Arc::clone(&keyring),
        stop.subscribe(),
    ));
    let acting = Acting {
        credentials: &credentials,
        access: access.as_ref(),
        declaration: &CdrDeclaration::default(),
        artefact_trust: &keys.artefact_trust,
        public_url: auth.public_url.as_deref(),
    };
    let lookup = Arc::new(keys.lookup);
    let subjects = subject::Keyring::of(store.pool(), keys.kek.as_ref(), &lookup);
    let scheduler = scheduler(&store, &cache, &lane, subjects.clone(), acting, &stop);
    let callbacks = callbacks(&store, &cache, subjects.clone(), acting);
    let journal = (Arc::clone(&lane), Arc::clone(&keyring));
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
    let ci = ci_run();
    let report = crate::usage_report::start(&usage_report, reported, started, ci).await;
    let shutdown_timeout = server.shutdown_timeout.get();
    let signal = stop_at_signal(lifecycle.clone(), stop);
    let served = run(listener, app, &server, lifecycle, signal)
        .await
        .map(|_drained| ())
        .map_err(ServeError::Serve);
    finish_lanes(scheduler, cdr_lanes, publisher, shutdown_timeout).await;
    for task in std::iter::once(follower).chain(report) {
        task.abort();
    }
    stop_recording(recording.as_ref(), forwarding, shutdown_timeout).await;
    background.abort();
    store.close().await;
    served
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use ferrotask_operator_api::settings::schema::Groups;

    use super::finish;
    use crate::journal::Lane;
    use crate::settings::snapshot::SettingsCache;

    #[tokio::test]
    async fn a_stopped_journal_publisher_ends_by_itself() {
        let cache = SettingsCache::unread().await;
        cache.serve(Groups::default());
        let lane = Lane::invented(cache.store());
        let stop = tokio::sync::watch::Sender::new(false);
        let publisher = tokio::spawn(lane.follow(
            Arc::clone(&cache),
            crate::journal::invented_keyring(),
            stop.subscribe(),
        ));
        tokio::task::yield_now().await;
        stop.send_replace(true);
        let ended = publisher.await;
        assert!(
            ended.is_ok(),
            "the publisher ends through its stop channel, never by an abort: {ended:?}"
        );
    }

    #[tokio::test]
    async fn a_lane_that_has_ended_finishes_by_itself() {
        let lane = tokio::spawn(async {});
        while !lane.is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(
            finish(lane, Duration::ZERO, "an ended lane").await,
            "a lane that ended is never aborted"
        );
    }

    #[tokio::test]
    async fn a_lane_that_does_not_end_is_aborted_past_the_bound() {
        let lane = tokio::spawn(std::future::pending::<()>());
        assert!(
            !finish(lane, Duration::ZERO, "a lane that never ends").await,
            "a lane past the bound is aborted"
        );
    }
}
