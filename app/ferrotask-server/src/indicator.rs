// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The readiness indicator of the store: down while no session reaches
//! PostgreSQL, and down while the schema owner has not applied every
//! migration of this build.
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
