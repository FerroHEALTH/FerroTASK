// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Deploying an approved artefact (`docs/architecture.md` sections 8.1,
//! 11.1 and 25.10).
//!
//! A deployment first checks that the artefact may be deployed: approved
//! for the OPT hashes it names, not retired, and not halted. It then
//! registers the artefact's stored queries on the CDR, the AQL each of its
//! data requirements compiles to (FerroTASK #314), and runs its deployment
//! steps against the CDR through the CDR port, in order. It writes the
//! deployment version with its journal entry only when every registration
//! and step succeeded, so a failure leaves no current deployment. The
//! readiness is read again under the deployment lock in the writing
//! transaction, so an approval retired or a halt set while the steps ran
//! refuses the write. No specification governs deployment: our own design.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ferrotask_engine::cdr::{CdrPort, Query, StoredQuery};
use ferrotask_engine::change::watch::WatchSpec;
use ferrotask_store::deployment::{
    DeploymentError, DeploymentId, NewVersion, Unready, Written, lock, readiness, write,
};
use ferrotask_store::store::Store;

use crate::journal::Lane;
use crate::priority::Priorities;
use serde_json::value::RawValue;

/// One thing a deployment does against the CDR before the artefact serves,
/// after its stored queries are registered.
pub trait Step<C: CdrPort>: Send + Sync {
    /// Returns the step's name, as a failure names it.
    fn name(&self) -> &'static str;

    /// Runs the step against `cdr`.
    fn run<'a>(
        &'a self,
        cdr: &'a C,
    ) -> Pin<Box<dyn Future<Output = Result<(), C::Error>> + Send + 'a>>;
}

/// One deployment to make: a new deployment, or a new version of one.
#[derive(Debug)]
pub struct Request<'a> {
    /// The deployment it versions with the version the new one must
    /// follow; `None` makes a new one.
    pub deployment: Option<(&'a DeploymentId, i32)>,
    /// The artefact.
    pub artefact_hash: [u8; 32],
    /// The OPT hashes the artefact compiled against, in its compile order.
    pub template_hashes: Vec<[u8; 32]>,
    /// The stored queries the artefact runs, each the AQL a data
    /// requirement of it compiles to under its derived name
    /// (`CompiledRequirement::stored_query`).
    pub stored_queries: &'a [StoredQuery],
    /// The watched variables of a Task Planning artefact; the stored query
    /// of each requirement with a `currency` is among `stored_queries`.
    pub watches: &'a [WatchSpec],
    /// What it serves, as a JSON object.
    pub settings: &'a RawValue,
    /// The subject of the person deploying.
    pub set_by: &'a str,
}

/// Why a deployment was not made. A step's failure carries the CDR's typed
/// error, with its status and request id and no error body (section 9.1).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DeployError<E: std::error::Error + 'static> {
    /// The artefact may not be deployed.
    #[error("the artefact cannot be deployed: {0}")]
    Unready(Unready),
    /// A stored query was not registered, so nothing was written.
    #[error("the stored query {} {} was not registered", .query.name(), .query.version())]
    Register {
        /// The stored query.
        query: Query,
        /// The CDR's failure.
        #[source]
        source: E,
    },
    /// A watched requirement's stored query is not among the deployment's,
    /// so a re-read could never learn when its newest entry turns stale.
    #[error(transparent)]
    Unregistered(#[from] Unregistered),
    /// A deployment step failed, so nothing was written.
    #[error("the deployment step {step} failed")]
    Step {
        /// The step's name.
        step: &'static str,
        /// The CDR's failure.
        #[source]
        source: E,
    },
    /// The store refused the read or the write.
    #[error(transparent)]
    Store(#[from] DeploymentError),
}

/// A watched requirement with a `currency` whose stored query the
/// deployment does not register.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the watched requirement {path} runs the stored query {} {}, which the deployment does not register", .query.name(), .query.version())]
pub struct Unregistered {
    /// The requirement's JSON pointer in its artefact.
    pub path: String,
    /// The stored query it runs.
    pub query: Query,
}

/// Checks that `stored_queries` registers each watched query a re-read runs.
///
/// That is the stored query, with its text, of every requirement of
/// `watches` that has a `currency` (PROC 2.0.0 draft, "Data requirements
/// and change detection").
///
/// # Errors
///
/// Returns the [`Unregistered`] of the first requirement whose query is
/// missing or registered with another text.
pub fn check_watched(
    watches: &[WatchSpec],
    artefact_hash: &[u8; 32],
    stored_queries: &[StoredQuery],
) -> Result<(), Unregistered> {
    for requirement in watches.iter().flat_map(WatchSpec::requirements) {
        if requirement.currency().is_none() {
            continue;
        }
        let needed = requirement.stored_query(artefact_hash);
        if !stored_queries.contains(&needed) {
            return Err(Unregistered {
                path: requirement.path().to_owned(),
                query: needed.query().clone(),
            });
        }
    }
    Ok(())
}

/// Deploys approved artefacts: the store, the journal lane the application
/// role signs and publishes through, and the steps every deployment runs.
pub struct Deployer<C: CdrPort> {
    store: Store,
    lane: Arc<Lane>,
    steps: Vec<Box<dyn Step<C>>>,
    priorities: Option<Priorities>,
}

impl<C: CdrPort> std::fmt::Debug for Deployer<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deployer")
            .field(
                "steps",
                &self
                    .steps
                    .iter()
                    .map(|step| step.name())
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl<C: CdrPort + Sync> Deployer<C> {
    /// Returns the deployer over `store`, journalling through `lane`, running
    /// `steps` in order.
    #[must_use]
    pub fn new(store: Store, lane: Arc<Lane>, steps: Vec<Box<dyn Step<C>>>) -> Self {
        Self {
            store,
            lane,
            steps,
            priorities: None,
        }
    }

    /// The deployer with every version written also reverting each A2b
    /// priority whose authorisation it ended, a lowered ceiling or a new
    /// artefact among them, through `priorities` (`docs/architecture.md`
    /// section 10.1).
    #[must_use]
    pub fn with_priorities(mut self, priorities: Priorities) -> Self {
        self.priorities = Some(priorities);
        self
    }

    /// Makes `request`: checks readiness, registers its stored queries and
    /// runs every step against `cdr`, then writes the version with its
    /// journal entry.
    ///
    /// # Errors
    ///
    /// Returns [`DeployError::Unregistered`] before anything else when a
    /// watched requirement's stored query is not registered,
    /// [`DeployError::Unready`] when the artefact may not be
    /// deployed, before or after the CDR calls, [`DeployError::Register`]
    /// when a stored query is not registered and [`DeployError::Step`] when
    /// a step fails, each with nothing written, and [`DeployError::Store`]
    /// when the store refuses a read or the write.
    pub async fn deploy(
        &self,
        cdr: &C,
        request: &Request<'_>,
    ) -> Result<Written, DeployError<C::Error>> {
        check_watched(
            request.watches,
            &request.artefact_hash,
            request.stored_queries,
        )?;
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(DeploymentError::Store)?;
        readiness(&mut conn, &request.artefact_hash, &request.template_hashes)
            .await?
            .map_err(DeployError::Unready)?;
        drop(conn);
        for stored in request.stored_queries {
            cdr.register_query(stored)
                .await
                .map_err(|source| DeployError::Register {
                    query: stored.query().clone(),
                    source,
                })?;
        }
        for step in &self.steps {
            step.run(cdr).await.map_err(|source| DeployError::Step {
                step: step.name(),
                source,
            })?;
        }
        let mut tx = self
            .store
            .pool()
            .begin()
            .await
            .map_err(DeploymentError::Store)?;
        lock(&mut tx).await?;
        readiness(&mut tx, &request.artefact_hash, &request.template_hashes)
            .await?
            .map_err(DeployError::Unready)?;
        let written = write(
            &mut tx,
            &NewVersion {
                deployment: request.deployment.map(|(id, _)| id),
                preceding: request.deployment.map(|(_, version)| version),
                artefact_hash: &request.artefact_hash,
                settings: request.settings,
                set_by: request.set_by,
            },
            self.lane.signer(),
            self.lane.view(),
        )
        .await?;
        tx.commit().await.map_err(DeploymentError::Store)?;
        self.lane.committed();
        if let Some(priorities) = &self.priorities {
            priorities.after_change().await;
        }
        Ok(written)
    }
}
