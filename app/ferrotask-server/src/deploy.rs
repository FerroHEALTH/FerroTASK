// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Deploying an approved artefact (`docs/architecture.md` sections 8.1,
//! 11.1 and 25.10).
//!
//! A deployment first checks that the artefact may be deployed: approved
//! for the OPT hashes it names, not retired, and not halted. It then runs
//! its deployment steps against the CDR through the CDR port, in order, and
//! writes the deployment version with its journal entry only when every
//! step succeeded, so a failed step leaves no current deployment. The
//! readiness is read again under the deployment lock in the writing
//! transaction, so an approval retired or a halt set while the steps ran
//! refuses the write. No specification governs deployment: our own design.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ferrotask_engine::cdr::CdrPort;
use ferrotask_store::deployment::{
    DeploymentError, DeploymentId, NewVersion, Unready, Written, lock, readiness, write,
};
use ferrotask_store::journal::JournalSigner;
use ferrotask_store::store::Store;
use serde_json::value::RawValue;

/// One thing a deployment does against the CDR before the artefact serves,
/// such as registering a `QUERY_CALL`'s query text as a stored query
/// (FerroTASK #314).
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
    /// The deployment it versions; `None` makes a new one.
    pub deployment: Option<&'a DeploymentId>,
    /// The artefact.
    pub artefact_hash: [u8; 32],
    /// The OPT hashes the artefact compiled against, in its compile order.
    pub template_hashes: Vec<[u8; 32]>,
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

/// Deploys approved artefacts: the store, the journal key the application
/// role signs with, and the steps every deployment runs.
pub struct Deployer<C: CdrPort> {
    store: Store,
    signer: Arc<dyn JournalSigner>,
    steps: Vec<Box<dyn Step<C>>>,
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
    /// Returns the deployer over `store`, signing with `signer`, running
    /// `steps` in order.
    #[must_use]
    pub fn new(store: Store, signer: Arc<dyn JournalSigner>, steps: Vec<Box<dyn Step<C>>>) -> Self {
        Self {
            store,
            signer,
            steps,
        }
    }

    /// Makes `request`: checks readiness, runs every step against `cdr`,
    /// then writes the version with its journal entry.
    ///
    /// # Errors
    ///
    /// Returns [`DeployError::Unready`] when the artefact may not be
    /// deployed, before or after the steps, [`DeployError::Step`] when a
    /// step fails, with nothing written, and [`DeployError::Store`] when the
    /// store refuses a read or the write.
    pub async fn deploy(
        &self,
        cdr: &C,
        request: &Request<'_>,
    ) -> Result<Written, DeployError<C::Error>> {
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
                deployment: request.deployment,
                artefact_hash: &request.artefact_hash,
                settings: request.settings,
                set_by: request.set_by,
            },
            self.signer.as_ref(),
        )
        .await?;
        tx.commit().await.map_err(DeploymentError::Store)?;
        Ok(written)
    }
}
