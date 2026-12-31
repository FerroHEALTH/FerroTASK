// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The stored queries of the deployments, registered again at a start
//! (`docs/architecture.md` section 9.2).
//!
//! A stored query is named by the hash of its AQL text, so a server whose
//! compiler writes another text runs a query no deployment has registered.
//! A start registers every query the deployed artefacts run, under the
//! service identity, and tries again until the CDR holds them all. An
//! evaluation or a re-read before that is refused by the CDR and fails; it
//! never reads as an empty record. No specification governs this: our own
//! design.

use std::sync::Arc;

use ferrotask_cdr::commit::point::{Reads, key_query};
use ferrotask_cdr::error::CdrError;
use ferrotask_engine::backoff::Backoff;
use ferrotask_engine::cdr::{CdrPort, StoredQuery};
use ferrotask_engine::change::watch::WatchSpec;
use ferrotask_engine::retrieve::versions::unfinished_query;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_store::deployment;
use ferrotask_store::library;
use ferrotask_store::store::Store;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use tokio::sync::watch;

use crate::deploy::{DefinitionError, watches};
use crate::hooks::catalog::StoreCatalog;
use crate::settings::snapshot::{SettingsCache, first_read};

/// Why the deployments' stored queries were not all registered.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RegistrationError {
    /// The store could not be read.
    #[error("the store could not be read")]
    Store(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The CDR refused or did not answer a registration.
    #[error("a stored query was not registered")]
    Register(#[source] CdrError),
}

/// Boxes a store failure.
fn store(error: impl std::error::Error + Send + Sync + 'static) -> RegistrationError {
    RegistrationError::Store(Box::new(error))
}

/// Returns every stored query the deployed artefacts run.
///
/// They are those of each module that loads and of the modules it imports,
/// those of each deployed work plan's watched requirements, and the query
/// for the unfinished versions. An artefact that does not read is logged
/// and left out.
///
/// # Errors
///
/// Returns [`RegistrationError::Store`] when a read fails.
pub async fn deployed(
    of: &Store,
    catalog: &StoreCatalog,
) -> Result<Vec<StoredQuery>, RegistrationError> {
    let mut queries = vec![unfinished_query(), key_query(Reads::Latest)];
    for module in catalog.deployed().await.map_err(store)?.iter() {
        queries.extend(module.module.stored_queries());
    }
    let mut conn = of.pool().acquire().await.map_err(store)?;
    // NOTE: a running execution keeps the definition version it started on, so every version ever deployed is registered.
    for (hash, template_hashes) in deployment::artefacts(&mut conn).await.map_err(store)? {
        let Some(artefact) = library::read(&mut conn, &hash).await.map_err(store)? else {
            continue;
        };
        if artefact.kind != ArtefactKind::Tp {
            continue;
        }
        let templates = library::templates(&mut conn, &template_hashes)
            .await
            .map_err(store)?
            .unwrap_or_default();
        let compiled = serde_json::from_slice::<WorkPlan>(&artefact.canonical)
            .map_err(|error| DefinitionError::<CdrError>::Definition(error.to_string()))
            .and_then(|plan| watches(&plan, &templates));
        match compiled {
            Ok(watches) => queries.extend(
                watches
                    .iter()
                    .flat_map(WatchSpec::requirements)
                    .map(ferrotask_engine::retrieve::compile::CompiledRequirement::stored_query),
            ),
            Err(error) => tracing::error!(
                artefact = %hex::encode(hash),
                error = %error,
                "a deployed work plan's requirements do not compile; its queries are not registered"
            ),
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    queries.retain(|stored| seen.insert(stored.query().clone()));
    Ok(queries)
}

/// Registers through `cdr` every stored query the deployed artefacts run
/// ([`deployed`]) and returns how many there are.
///
/// # Errors
///
/// Returns [`RegistrationError`] when the store is not read or the CDR
/// refuses a registration.
pub async fn register<C: CdrPort<Error = CdrError> + Sync>(
    of: &Store,
    catalog: &StoreCatalog,
    cdr: &C,
) -> Result<usize, RegistrationError> {
    let queries = deployed(of, catalog).await?;
    for query in &queries {
        cdr.register_query(query)
            .await
            .map_err(RegistrationError::Register)?;
    }
    Ok(queries.len())
}

/// Registers the deployments' stored queries once the settings are read,
/// and tries again after each failure until it is done or `stop` is set.
pub async fn run<C: CdrPort<Error = CdrError> + Sync>(
    of: Store,
    catalog: StoreCatalog,
    settings: Arc<SettingsCache>,
    cdr: C,
    mut stop: watch::Receiver<bool>,
) {
    if !first_read(settings.listening(), &mut stop).await {
        return;
    }
    let backoff =
        Backoff::rounds(std::num::NonZeroU64::new(5).unwrap_or(std::num::NonZeroU64::MIN));
    let mut failures = 0_u32;
    while !*stop.borrow_and_update() {
        match register(&of, &catalog, &cdr).await {
            Ok(registered) => {
                tracing::info!(registered, "the deployments' stored queries are registered");
                return;
            }
            Err(error) => {
                failures = failures.saturating_add(1);
                tracing::warn!(
                    error = %error,
                    cause = std::error::Error::source(&error).map(tracing::field::display),
                    "the deployments' stored queries are not all registered; evaluations and re-reads fail until they are"
                );
            }
        }
        tokio::select! {
            () = tokio::time::sleep(backoff.round_wait(failures, 1.0)) => {}
            changed = stop.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}
