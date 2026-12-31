// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Deploying an approved artefact (`docs/architecture.md` sections 8.1,
//! 11.1 and 25.10).
//!
//! [`Deployer::deploy_definition`] is the one path for a decision module and
//! a work plan alike (the governance profile, `DEPLOYMENT`): it finds the
//! definition the deployment names, refuses a lifecycle state its kind does
//! not deploy and a member that does not apply to its kind, and compiles
//! the stored queries it runs, a module's data requirements as a plan's
//! watched requirements. A deployment first checks that the artefact may be
//! deployed: approved for the OPT hashes it names, not retired, and not
//! halted. It then registers the artefact's stored queries on the CDR, the
//! AQL each of its data requirements compiles to (FerroTASK #314). It writes the
//! deployment version with its journal entry only when every registration
//! succeeded, so a failure leaves no current deployment. The readiness is
//! read again under the deployment lock in the writing transaction, so an
//! approval retired or a halt set while the queries were registered
//! refuses the write. [`Deployer::withdraw`] ends a deployment by a version
//! that binds what its latest binds, marked withdrawn. No specification
//! governs deployment: our own design.

use std::sync::Arc;

use ferrotask_cdr::commit::point;
use ferrotask_engine::cdr::{CdrPort, Query, StoredQuery};
use ferrotask_engine::change::watch::WatchSpec;
use ferrotask_store::deployment::{
    DeploymentError, DeploymentId, NewVersion, Unready, Written, current, lock, readiness, write,
};
use ferrotask_store::store::Store;

use ferrotask_cds::refusal::LoadCode;
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::change::watch::specs;
use ferrotask_engine::governance::{Deployment, ParameterRefusal};
use ferrotask_engine::retrieve::compile::CompiledRequirement;
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::artefact::ArtefactError;
use ferrotask_store::library;
use ferrotask_store::lifecycle;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

use crate::hooks::catalog::{Unloadable, deployable};
use crate::journal::Lane;
use crate::unstarted::{unstarted, warning};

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
    /// requirement of it compiles to under the hash of its text
    /// (`CompiledRequirement::stored_query`).
    pub stored_queries: &'a [StoredQuery],
    /// The watched variables of a Task Planning artefact; the stored query
    /// of each requirement with a `currency` is among `stored_queries`.
    pub watches: &'a [WatchSpec],
    /// The deployment (the governance profile, `DEPLOYMENT`); the members
    /// the engine assigns are not stored.
    pub settings: &'a Deployment,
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
    stored_queries: &[StoredQuery],
) -> Result<(), Unregistered> {
    for requirement in watches.iter().flat_map(WatchSpec::requirements) {
        if requirement.currency().is_none() {
            continue;
        }
        let needed = requirement.stored_query();
        if !stored_queries.contains(&needed) {
            return Err(Unregistered {
                path: requirement.path().to_owned(),
                query: needed.query().clone(),
            });
        }
    }
    Ok(())
}

/// Why a deployment of a definition was not made.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DefinitionError<E: std::error::Error + 'static> {
    /// No definition is loaded under the identifier the deployment names.
    #[error("no definition is loaded under the identifier")]
    NotLoaded,
    /// The work plan's lifecycle state, its latest move or its
    /// description's, is neither `published` nor `release_candidate`.
    #[error("the work plan's lifecycle state admits no execution, so no deployment")]
    Lifecycle,
    /// The definition is not approved.
    #[error("the definition is not approved")]
    NotApproved,
    /// An OPT the approval names is not stored.
    #[error("an OPT the approval names is not stored")]
    Unstored,
    /// The definition does not read or its requirements do not compile.
    #[error("{0}")]
    Definition(String),
    /// The deployment fails load checks, each as its code and detail.
    #[error("the deployment fails one or more load checks")]
    Refused(Vec<(String, String)>),
    /// A work plan's deployment states a parameter value the plan refuses.
    #[error(transparent)]
    Parameter(#[from] ParameterRefusal),
    /// The deployment was not made.
    #[error(transparent)]
    Deploy(#[from] DeployError<E>),
    /// The store could not be read.
    #[error("the store could not be read")]
    Store(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl<E: std::error::Error + 'static> From<ArtefactError> for DefinitionError<E> {
    fn from(error: ArtefactError) -> Self {
        Self::Store(Box::new(error))
    }
}

impl<E: std::error::Error + 'static> From<Unloadable> for DefinitionError<E> {
    fn from(unloadable: Unloadable) -> Self {
        match unloadable {
            Unloadable::Refused(error) => Self::Refused(error.coded()),
            Unloadable::Unread(why) => Self::Definition(why),
            Unloadable::Store(error) => Self::Store(Box::new(error)),
        }
    }
}

/// One deployment of a definition to make.
#[derive(Debug)]
pub struct Definition<'a> {
    /// The deployment, without the members the engine assigns.
    pub deployment: &'a Deployment,
    /// The deployment it versions with the version the new one must
    /// follow; `None` makes a new one.
    pub existing: Option<(&'a DeploymentId, i32)>,
    /// The subject of the person deploying.
    pub set_by: &'a str,
}

/// The refusals of each member of a work plan's `deployment` that applies
/// only to a decision module (the governance profile, `L-DEPLOYMENT-MEMBER`).
fn misplaced(deployment: &Deployment) -> Vec<(String, String)> {
    deployment
        .module_members()
        .into_iter()
        .map(|pointer| {
            let code = LoadCode::DeploymentMember.to_string();
            let detail = format!("{code} {pointer}: the member does not apply to the definition");
            (code, detail)
        })
        .collect()
}

/// The watched variables of `plan`'s context, each requirement compiled
/// against `templates`.
pub(crate) fn watches<E: std::error::Error + 'static>(
    plan: &WorkPlan,
    templates: &[(String, Vec<u8>)],
) -> Result<Vec<WatchSpec>, DefinitionError<E>> {
    let mut parsed = Vec::with_capacity(templates.len());
    for (_, content) in templates {
        let text = std::str::from_utf8(content)
            .map_err(|error| DefinitionError::Store(Box::new(error)))?;
        parsed.push(
            openehr_its::opt14::from_xml(text)
                .map_err(|error| DefinitionError::Store(Box::new(error)))?,
        );
    }
    let templates =
        Templates::new(parsed).map_err(|error| DefinitionError::Definition(error.to_string()))?;
    specs(
        plan.context.as_deref().unwrap_or_default(),
        openehr_rm::Generation::V1_2,
        &templates,
        "/context",
    )
    .map_err(|error| DefinitionError::Definition(error.to_string()))
}

/// Returns the stored queries an execution of a work plan runs: the one of
/// each requirement of `watches`, and the key query a performer's commit asks
/// the CDR first, for a plan that names one of `templates`, since only such a plan
/// has a task that writes a composition.
pub(crate) fn plan_queries(
    watches: &[WatchSpec],
    templates: &[(String, Vec<u8>)],
) -> Vec<StoredQuery> {
    watches
        .iter()
        .flat_map(WatchSpec::requirements)
        .map(CompiledRequirement::stored_query)
        .chain((!templates.is_empty()).then(|| point::key_query(point::Reads::Latest)))
        .collect()
}

/// Deploys approved artefacts: the store and the journal lane the
/// application role signs and publishes through.
#[derive(Debug)]
pub struct Deployer {
    store: Store,
    lane: Arc<Lane>,
}

impl Deployer {
    /// Returns the deployer over `store`, journalling through `lane`.
    #[must_use]
    pub fn new(store: Store, lane: Arc<Lane>) -> Self {
        Self { store, lane }
    }

    /// Deploys the decision module or work plan `definition` names, its
    /// stored queries registered with `cdr` and a module's signature
    /// checked under `keyring`; returns the version written with the
    /// definition's content hash.
    ///
    /// # Errors
    ///
    /// Returns [`DefinitionError`] for no such definition, a work plan in a
    /// lifecycle state it does not deploy in, one not approved or whose OPTs
    /// are not stored, a module that does not load, a deployment failing a
    /// load check, a module's lifecycle state among them, and every
    /// [`DeployError`].
    pub async fn deploy_definition<C: CdrPort + Sync>(
        &self,
        cdr: &C,
        keyring: &Keyring,
        definition: &Definition<'_>,
    ) -> Result<(Written, [u8; 32]), DefinitionError<C::Error>> {
        let deployment = definition.deployment;
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| DefinitionError::Store(Box::new(error)))?;
        let stored = library::by_declared_id(&mut conn, None, &deployment.definition)
            .await?
            .ok_or(DefinitionError::NotLoaded)?;
        let hash = stored.content_hash;
        let state =
            LifecycleState::named(&lifecycle::state(&mut conn, &hash, &stored.canonical).await?);
        let template_hashes = library::approved_templates(&mut conn, &hash)
            .await?
            .ok_or(DefinitionError::NotApproved)?;
        let templates = library::templates(&mut conn, &template_hashes)
            .await?
            .ok_or(DefinitionError::Unstored)?;
        let (stored_queries, watches): (Vec<StoredQuery>, Vec<WatchSpec>) = match stored.kind {
            ArtefactKind::Cds => {
                let state = state.ok_or_else(|| {
                    DefinitionError::Definition(
                        "the module names no lifecycle state the drafts spell".to_owned(),
                    )
                })?;
                let module = deployable(
                    &mut conn,
                    &stored.declared_id,
                    templates.into_iter().map(|(_, content)| content).collect(),
                    keyring,
                    state,
                    (deployment, definition.existing.is_none()),
                )
                .await?;
                (module.stored_queries(), Vec::new())
            }
            ArtefactKind::Tp => {
                // NOTE: PROC 2.0.0 draft, "Execution operations": create_execution refuses a plan not in published or release_candidate, so no deployment serves one.
                if !state.is_some_and(LifecycleState::admits_execution) {
                    return Err(DefinitionError::Lifecycle);
                }
                let refused = misplaced(deployment);
                if !refused.is_empty() {
                    return Err(DefinitionError::Refused(refused));
                }
                let plan: WorkPlan =
                    serde_json::from_slice(&stored.canonical).map_err(|_not_a_plan| {
                        DefinitionError::Definition(
                            "the definition is no WORK_PLAN; a TASK_DEFINITION is deployed with its plan"
                                .to_owned(),
                        )
                    })?;
                for part in unstarted(&stored.canonical)
                    .map_err(|error| DefinitionError::Definition(error.to_string()))?
                {
                    tracing::warn!(definition = %deployment.definition, "{}", warning(&part));
                }
                deployment
                    .check_parameters(&plan)
                    .map_err(DefinitionError::Parameter)?;
                let watches = watches(&plan, &templates)?;
                (plan_queries(&watches, &templates), watches)
            }
        };
        drop(conn);
        let written = self
            .deploy(
                cdr,
                &Request {
                    deployment: definition.existing,
                    artefact_hash: hash,
                    template_hashes,
                    stored_queries: &stored_queries,
                    watches: &watches,
                    settings: deployment,
                    set_by: definition.set_by,
                },
            )
            .await?;
        Ok((written, hash))
    }

    /// Makes `request`: checks readiness and registers its stored queries
    /// with `cdr`, then writes the version with its journal entry.
    ///
    /// # Errors
    ///
    /// Returns [`DeployError::Unregistered`] before anything else when a
    /// watched requirement's stored query is not registered,
    /// [`DeployError::Unready`] when the artefact may not be
    /// deployed, before or after the CDR calls, [`DeployError::Register`]
    /// when a stored query is not registered, with nothing written, and [`DeployError::Store`]
    /// when the store refuses a read or the write.
    pub async fn deploy<C: CdrPort + Sync>(
        &self,
        cdr: &C,
        request: &Request<'_>,
    ) -> Result<Written, DeployError<C::Error>> {
        check_watched(request.watches, request.stored_queries)?;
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
        let settings = serde_json::value::to_raw_value(&Deployment {
            deployed_by: None,
            deployed_time: None,
            ..request.settings.clone()
        })
        .map_err(|error| DeploymentError::Store(sqlx::Error::Encode(Box::new(error))))?;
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
                settings: &settings,
                set_by: request.set_by,
                withdrawn: false,
            },
            self.lane.signer(),
            self.lane.view(),
        )
        .await?;
        tx.commit().await.map_err(DeploymentError::Store)?;
        self.lane.committed();
        Ok(written)
    }

    /// Withdraws the deployment `id`, whose latest version must be `latest`,
    /// for `set_by`: writes the next version, binding the artefact and
    /// settings of the latest one and marked withdrawn, with its journal
    /// entry (the FerroHEALTH governance profile, "Deployments").
    ///
    /// # Errors
    ///
    /// Returns [`DeploymentError::UnknownDeployment`] for no such
    /// deployment, [`DeploymentError::Withdrawn`] for one withdrawn
    /// already, [`DeploymentError::Stale`] when `latest` is not its latest
    /// version, and [`DeploymentError::Store`] or
    /// [`DeploymentError::Journal`] when the store refuses the write.
    pub async fn withdraw(
        &self,
        id: &DeploymentId,
        latest: i32,
        set_by: &str,
    ) -> Result<Written, DeploymentError> {
        let mut tx = self.store.pool().begin().await?;
        lock(&mut tx).await?;
        let found = current(&mut tx, id)
            .await?
            .ok_or_else(|| DeploymentError::UnknownDeployment(id.clone()))?;
        let artefact_hash: [u8; 32] = found
            .artefact_hash
            .as_slice()
            .try_into()
            .map_err(|_not_32_bytes| DeploymentError::ArtefactHash)?;
        let settings = serde_json::value::RawValue::from_string(found.settings)
            .map_err(|error| DeploymentError::Store(sqlx::Error::Decode(Box::new(error))))?;
        let written = write(
            &mut tx,
            &NewVersion {
                deployment: Some(id),
                preceding: Some(latest),
                artefact_hash: &artefact_hash,
                settings: &settings,
                set_by,
                withdrawn: true,
            },
            self.lane.signer(),
            self.lane.view(),
        )
        .await?;
        tx.commit().await?;
        self.lane.committed();
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_cdr::commit::point;

    use super::plan_queries;

    #[test]
    fn a_plan_with_a_template_registers_the_query_its_commits_ask_first() {
        let template = ("example.follow_up_note.v1".to_owned(), Vec::new());
        assert_eq!(
            vec![point::key_query(point::Reads::Latest)],
            plan_queries(&[], &[template])
        );
    }

    #[test]
    fn a_plan_without_a_template_registers_no_query_of_its_own() {
        assert_eq!(Vec::<super::StoredQuery>::new(), plan_queries(&[], &[]));
    }
}
