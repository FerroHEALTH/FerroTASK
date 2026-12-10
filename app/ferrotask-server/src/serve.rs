// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `serve`: the store's pool as the application role, the readiness
//! registry, and the family's stack around the routes, served until the
//! process is asked to stop and drained within its bound.
//!
//! The API routes join with their own issues; until then the stack serves
//! the health routes under `{base}`. No specification governs this: our own
//! design.

use std::sync::Arc;

use axum::Router;
use ferrohealth_health::lifecycle::Lifecycle;
use ferrohealth_health::registry::Registry;
use ferrohealth_server::build_info::BuildInfo;
use ferrohealth_server::health::Health;
use ferrohealth_server::serve::{ServeError as StackError, run, shutdown_signal};
use ferrohealth_server::stack::{self, StackPolicy};
use ferrohealth_telemetry::request_log::RequestLog;
use ferrohealth_telemetry::telemetry::Telemetry;
use ferrotask_store::journal::JournalSigner;
use ferrotask_store::sink::Sink;
use ferrotask_store::store::Store;
use tokio::net::TcpListener;

use crate::METER;
use crate::config::Settings;
use crate::indicator::{CdrIndicator, SettingsIndicator, SnapshotIndicator, StoreIndicator, facts};
use crate::journal::Lane;
use crate::settings::snapshot::SettingsCache;
use crate::usage_report::Reported;

/// How often a replica rereads the settings besides on each notification.
// TODO(#477): read the settings on each scheduler tick once the scheduler exists.
pub const REFRESH_TICK: std::time::Duration = std::time::Duration::from_secs(2);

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
}

/// Serves `settings` until `SIGTERM` or `SIGINT`, then withdraws readiness
/// and finishes the requests in flight within `server.shutdown_timeout`.
///
/// Beside it the journal lane signs with `journal` and publishes to `sink`
/// after each commit and on every publish interval (section 8.5).
///
/// The store's pool opens no session until readiness asks, so the server
/// starts while its database is down and reports it not ready.
///
/// # Errors
///
/// Returns [`ServeError::Bind`] when the listener cannot be bound and
/// [`ServeError::Serve`] when its TLS cannot be set up or serving fails.
pub async fn serve(
    settings: Settings,
    journal: Arc<dyn JournalSigner>,
    sink: Sink,
    telemetry: Arc<Telemetry>,
) -> Result<(), ServeError> {
    let Settings {
        profile,
        server,
        telemetry: section,
        store,
        usage_report,
        ..
    } = settings;
    let started = std::time::Instant::now();
    let window = Arc::new(crate::usage_report::window());
    let store = Store::lazy(&store.application, store.pool_size);
    let cache = SettingsCache::new(store.clone());
    let follower = tokio::spawn(Arc::clone(&cache).follow(REFRESH_TICK));
    let lane = Lane::new(store.clone(), sink, journal);
    let publisher = tokio::spawn(Arc::clone(&lane).follow(Arc::clone(&cache)));
    let registry = Registry::default()
        .and(Arc::new(StoreIndicator::new(store.clone())))
        .and(Arc::new(SettingsIndicator::new(Arc::clone(&cache))))
        .and(Arc::new(SnapshotIndicator::new(Arc::clone(&cache))))
        .and(Arc::new(CdrIndicator::new(Arc::clone(&cache))));
    let lifecycle = Lifecycle::default();
    let meter = telemetry.meter(METER);
    let policy = StackPolicy {
        request_log: RequestLog::new(&section.logged_query_parameters)
            .with_metrics(&meter)
            .with_recorder(window.clone()),
        meter: Some(meter),
        ..StackPolicy::default()
    };
    let reported = Reported::new(
        profile,
        registry.clone(),
        lifecycle.clone(),
        Arc::clone(&window),
    );
    let app = stack::app(
        Router::new(),
        Health::new(registry, lifecycle.clone()).with_info(
            BuildInfo::new("ferrotask", env!("CARGO_PKG_VERSION")),
            facts(Arc::clone(&cache)),
        ),
        &server,
        policy,
    );
    let listener = TcpListener::bind(server.listen)
        .await
        .map_err(ServeError::Bind)?;
    tracing::info!(
        listen = %listener.local_addr().map_err(ServeError::Bind)?,
        base_path = server.base_path.as_str(),
        version = env!("CARGO_PKG_VERSION"),
        "ferrotask serving"
    );
    let ci = ferrohealth_usage_report::section::ci_of(|name| std::env::var(name).ok());
    let report = crate::usage_report::start(&usage_report, reported, started, ci).await;
    let draining = lifecycle.clone();
    let signal = async move {
        shutdown_signal().await;
        draining.drain();
    };
    let served = run(listener, app, &server, lifecycle, signal)
        .await
        .map(|_drained| ())
        .map_err(ServeError::Serve);
    follower.abort();
    publisher.abort();
    if let Some(report) = report {
        report.abort();
    }
    store.close().await;
    served
}
