// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The readiness indicators of the store and of the value snapshots.
//!
//! The store is down while no session reaches PostgreSQL or the schema
//! owner has not applied every migration of this build. The snapshot
//! indicator is degraded while snapshots are on, so the health document
//! says the store holds priority-category data.
//!
//! No specification governs health probes: our own design.

use ferrohealth_health::registry::{Check, HealthIndicator, Outcome};
use ferrotask_store::store::{Schema, Store};

/// The name the indicator answers under in the readiness document.
pub const NAME: &str = "store";

/// Asks the store which migrations are applied.
#[derive(Debug, Clone)]
pub struct StoreIndicator {
    store: Store,
}

impl StoreIndicator {
    /// Returns the indicator of `store`.
    #[must_use]
    pub fn new(store: Store) -> Self {
        Self { store }
    }
}

impl HealthIndicator for StoreIndicator {
    fn name(&self) -> &'static str {
        NAME
    }

    fn check(&self) -> Check<'_> {
        Box::pin(async move {
            match self.store.schema().await {
                Ok(Schema::Current) => Outcome::up(),
                Ok(Schema::Behind { missing }) => Outcome::down(format!(
                    "{missing} migration(s) are not applied; run ferrotask migrate"
                )),
                // NOTE: no specification governs this: our own design; the driver's message may name the host, so only the fact goes out.
                Err(_unreachable) => Outcome::down("the store does not answer"),
            }
        })
    }
}

/// The name the snapshot indicator answers under in the readiness document.
pub const SNAPSHOTS: &str = "value_snapshots";

/// Says in the health document that value snapshots are on: registered only
/// then, and always degraded, which keeps the server ready
/// (`docs/architecture.md` section 8.4).
#[derive(Debug, Clone, Copy, Default)]
pub struct SnapshotIndicator;

impl HealthIndicator for SnapshotIndicator {
    fn name(&self) -> &'static str {
        SNAPSHOTS
    }

    fn check(&self) -> Check<'_> {
        Box::pin(async move { Outcome::degraded(SNAPSHOT_NOTICE) })
    }
}

/// What the start log and the health document say while snapshots are on.
pub const SNAPSHOT_NOTICE: &str =
    "value snapshots are on: decision records store each input's value, priority-category data";
