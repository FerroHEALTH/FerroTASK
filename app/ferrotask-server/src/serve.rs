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
use ferrohealth_server::health::Health;
use ferrohealth_server::serve::{ServeError as StackError, run, shutdown_signal};
use ferrohealth_server::stack::{self, StackPolicy};
use ferrohealth_telemetry::request_log::RequestLog;
use ferrohealth_telemetry::telemetry::Telemetry;
use ferrotask_engine::decision::Snapshots;
use ferrotask_store::store::Store;
use tokio::net::TcpListener;

use crate::METER;
use crate::config::Settings;
use crate::indicator::{SNAPSHOT_NOTICE, SnapshotIndicator, StoreIndicator};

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
/// The store's pool opens no session until readiness asks, so the server
/// starts while its database is down and reports it not ready.
///
/// # Errors
///
/// Returns [`ServeError::Bind`] when the listener cannot be bound and
/// [`ServeError::Serve`] when its TLS cannot be set up or serving fails.
pub async fn serve(settings: Settings, telemetry: Arc<Telemetry>) -> Result<(), ServeError> {
    let Settings {
        server,
        telemetry: section,
        store,
        decision_record,
        ..
    } = settings;
    let store = Store::lazy(&store.application, store.pool_size);
    let mut registry = Registry::default().and(Arc::new(StoreIndicator::new(store.clone())));
    if decision_record.snapshots == Snapshots::On {
        tracing::warn!("{SNAPSHOT_NOTICE}");
        registry = registry.and(Arc::new(SnapshotIndicator));
    }
    let lifecycle = Lifecycle::default();
    let meter = telemetry.meter(METER);
    let policy = StackPolicy {
        request_log: RequestLog::new(&section.logged_query_parameters).with_metrics(&meter),
        meter: Some(meter),
        ..StackPolicy::default()
    };
    let app = stack::app(
        Router::new(),
        Health::new(registry, lifecycle.clone()),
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
    let draining = lifecycle.clone();
    let signal = async move {
        shutdown_signal().await;
        draining.drain();
    };
    let served = run(listener, app, &server, lifecycle, signal)
        .await
        .map(|_drained| ())
        .map_err(ServeError::Serve);
    store.close().await;
    served
}
