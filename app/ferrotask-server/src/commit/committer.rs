// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The committer's construction, and the CDR write of one point under its
//! key (`docs/architecture.md` section 9.4).

use super::{CommitError, Committer, Ended, IN_FLIGHT, Kept, LEASE, service};
use ferrotask_cdr::commit::key::CommitKey;
use ferrotask_cdr::commit::point::{self, Attempt, AttemptError, Outcome, Reads};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_store::seal::Kek;
use ferrotask_store::store::Store;
use serde_json::value::RawValue;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

impl<P: CdrPort<Error = CdrError> + Sync> Committer<P> {
    /// Takes the store, the CDR adapter acting for the service identity,
    /// that identity's OAuth 2.0 `client_id`, the key-encryption key the
    /// points' keys are wrapped under and the backoff a failed attempt waits
    /// by.
    #[must_use]
    pub fn new(store: Store, cdr: P, client_id: &str, kek: Arc<Kek>, backoff: Backoff) -> Self {
        Self {
            store,
            cdr,
            audit_party: service(client_id),
            kek,
            backoff,
            draw: rand::random::<f64>,
            registered: AtomicBool::new(false),
            authority: None,
            journal: None,
            claimant: crate::scheduler::claimant(),
            lease: LEASE,
            in_flight: IN_FLIGHT,
        }
    }

    /// Returns this committer attempting up to `in_flight` points side by
    /// side, at least one.
    #[must_use]
    pub fn with_in_flight(mut self, in_flight: usize) -> Self {
        self.in_flight = in_flight.max(1);
        self
    }

    /// Returns this committer claiming each point for `lease`, the longest
    /// a replica that dies mid-attempt keeps the point from the others.
    #[must_use]
    pub fn with_lease(mut self, lease: Duration) -> Self {
        self.lease = lease;
        self
    }

    /// Returns this committer re-running, through `authority`, the run-time
    /// checks of an unattended score before each write of a point keyed to
    /// its decision record (`docs/architecture.md` section 10.3). Without
    /// it, such a point is held and never written.
    #[must_use]
    pub fn with_authority(mut self, authority: crate::authority::Authority) -> Self {
        self.authority = Some(authority);
        self
    }

    /// Returns this committer stating through `journal` each commit that was
    /// in flight when its subject was erased and reached the CDR, or may
    /// have (`docs/architecture.md` section 8.5). Without it, the log alone
    /// says so.
    #[must_use]
    pub fn with_journal(mut self, journal: Arc<crate::journal::Lane>) -> Self {
        self.journal = Some(journal);
        self
    }

    /// Returns this committer with `draw` as the source of the backoff's
    /// uniform draw, for a test that fixes it.
    #[must_use]
    pub fn with_draw(mut self, draw: fn() -> f64) -> Self {
        self.draw = draw;
        self
    }

    /// Registers the key query once per committer; a failed registration
    /// fails the attempt that needed it.
    async fn register(&self) -> Result<(), CdrError> {
        if self.registered.load(Ordering::Acquire) {
            return Ok(());
        }
        self.cdr
            .register_query(&point::key_query(Reads::Every))
            .await?;
        self.registered.store(true, Ordering::Release);
        Ok(())
    }
}

impl<P: CdrPort<Error = CdrError> + Sync> Committer<P> {
    /// Re-runs, inside `tx`, the run-time checks of an unattended score of
    /// the output `output` on the program `artefact` was last approved
    /// with; `false` without an authority or when a check fails (CDS 3.0.0
    /// draft master03).
    pub(super) async fn authorised(
        &self,
        tx: &mut sqlx::PgConnection,
        artefact: &[u8; 32],
        output: &str,
    ) -> Result<bool, CommitError> {
        let Some(authority) = &self.authority else {
            return Ok(false);
        };
        let templates = ferrotask_store::artefact::approved_templates(&mut *tx, artefact)
            .await
            .map_err(|error| CommitError::Act(Box::new(error)))?;
        let standing = authority
            .standing(tx, (artefact, &templates), output, true)
            .await
            .map_err(|error| CommitError::Act(Box::new(error)))?;
        Ok(standing.is_ok())
    }

    /// Asks the CDR for `key` and writes `composition` once when it holds
    /// none (section 9.4).
    pub(super) async fn write(
        &self,
        ehr: &EhrId,
        key: &CommitKey,
        composition: Box<RawValue>,
        description: Option<&str>,
    ) -> Result<Outcome, AttemptError> {
        self.register().await?;
        point::attempt(
            &self.cdr,
            Attempt {
                ehr,
                key,
                reads: Reads::Every,
                composition,
                committer: &self.audit_party,
                description,
            },
        )
        .await
    }

    /// Asks the CDR for `key` only: a composition found is adopted, and
    /// otherwise the point is held.
    pub(super) async fn ask(&self, ehr: &EhrId, key: &CommitKey) -> Result<Ended, AttemptError> {
        self.register().await?;
        let found = point::lookup(&self.cdr, ehr, key, Reads::Every).await?;
        Ok(found.map_or(Ended::Held, |version| {
            Ended::Commit(Outcome::Adopted(version))
        }))
    }

    /// Asks the CDR for `key` as `ask` does, for a point a halt
    /// holds, and holds it too when the CDR could not be asked, keeping the
    /// failure (section 25.10).
    pub(super) async fn reconcile(
        &self,
        ehr: &EhrId,
        key: &CommitKey,
    ) -> (Result<Ended, AttemptError>, Kept) {
        match self.ask(ehr, key).await {
            Ok(ended) => (Ok(ended), Kept::default()),
            Err(error) => (Ok(Ended::Held), Kept::of(&error)),
        }
    }
}
