// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The re-reads of watched variables, taken on each scheduler tick (PROC
//! 2.0.0 draft, "Data requirements and change detection";
//! `docs/architecture.md` section 9.3).
//!
//! A reached item arms one watch per requirement of each `on_change`
//! variable its waiting conditions read; the change lane's sink
//! ([`crate::watch`]) records a re-read for each watch a change matches.
//! [`Rereader::drain`] takes up to [`EXECUTIONS_PER_DRAIN`] executions with
//! a variable due, by a pending re-read or a watch whose newest entry passed
//! its currency, and reads each due variable again through its populating
//! call under FerroTASK's service identity
//! ([`ferrotask_store::reread::reread`]), which stores the value with its
//! `CONTEXT_EVENT` and re-evaluates only the conditions that read it. Each
//! variable's requirements are compiled against the OPTs its definition's
//! approval names, as at deployment. A read that fails leaves its re-reads
//! for the next tick. No specification governs the lane: our own design.

use std::collections::BTreeMap;
use std::sync::Arc;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_engine::change::watch::{WatchSpec, specs};
use ferrotask_engine::retrieve::templates::Templates;
use ferrotask_store::library;
use ferrotask_store::reread::{self, Rereading};
use ferrotask_store::seal::Kek;
use ferrotask_store::store::Store;
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use ferrotask_store::watch;
use openehr_proc::draft::proc_2_0::definition::call::Call;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::external_variable::ExternalVariable;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

use crate::audit::cdr::Recorded;
use crate::scheduler::DATA_CATEGORY;
use crate::worklist::NoSystems;

/// The most executions one drain reads again, so a backlog never starves
/// the tick.
pub const EXECUTIONS_PER_DRAIN: i64 = 16;

/// Why an execution's variables could not be read again; its re-reads stay.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RereadsError {
    /// A store statement failed.
    #[error("a re-read statement failed")]
    Store(#[from] sqlx::Error),
    /// The watches could not be read.
    #[error("the due watches could not be read")]
    Watch(#[from] watch::WatchError),
    /// The subject key could not be opened.
    #[error("the subject key could not be opened")]
    Subject(#[from] subject::SubjectError),
    /// The definition or its OPTs could not be read.
    #[error("the definition or its templates could not be read")]
    Library(#[from] ferrotask_store::artefact::ArtefactError),
    /// The execution, its subject key, its approval or an OPT is missing,
    /// or a due variable is no watched variable of its definition.
    #[error("a watched execution's {0} is missing")]
    Missing(&'static str),
    /// The definition is no `WORK_PLAN`.
    #[error("the definition of a watched execution does not read")]
    Plan(#[source] serde_json::Error),
    /// An OPT the approval names does not read.
    #[error("an OPT of a watched execution's definition does not read")]
    Template(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The variable was not read again; its re-reads stay.
    #[error("the variable {variable} was not read again")]
    Read {
        /// The variable.
        variable: String,
        /// Why.
        #[source]
        cause: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A variable's requirements do not compile against the OPTs.
    #[error("a watched variable's requirements do not compile")]
    Spec(#[source] ferrotask_engine::change::watch::WatchError),
    /// A variable maps inputs, which the lane does not evaluate.
    #[error("the watched variable {0} maps inputs, which a re-read does not evaluate")]
    Inputs(String),
}

/// The re-reads of one replica.
pub struct Rereader {
    store: Store,
    cdr: Recorded<ItsRestCdr>,
    client_id: String,
    kek: Arc<Kek>,
}

impl std::fmt::Debug for Rereader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rereader")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

/// What one drain did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Drained {
    /// The variables read again.
    pub read: usize,
    /// The executions left for the next tick, a read having failed.
    pub left: usize,
}

impl Rereader {
    /// The re-reads over `store`, reading through `cdr` as the service
    /// identity `client_id` and opening subject keys under `kek`.
    #[must_use]
    pub fn new(store: Store, cdr: Recorded<ItsRestCdr>, client_id: String, kek: Arc<Kek>) -> Self {
        Self {
            store,
            cdr,
            client_id,
            kek,
        }
    }

    /// Reads again every due variable of up to [`EXECUTIONS_PER_DRAIN`]
    /// executions at `now`.
    ///
    /// # Errors
    ///
    /// Returns [`RereadsError`] when the due executions cannot be listed;
    /// an execution whose own read fails is logged and stays.
    pub async fn drain(&self, now: &jiff::ZonedDateTime) -> Result<Drained, RereadsError> {
        let mut drained = Drained::default();
        let due = {
            let mut conn = self.store.pool().acquire().await?;
            watch::executions_due(&mut conn, now.timestamp(), EXECUTIONS_PER_DRAIN).await?
        };
        for (execution_id, key_id) in due {
            match self.execution(execution_id, key_id, now).await {
                Ok(read) => drained.read = drained.read.saturating_add(read),
                Err(failure) => {
                    tracing::warn!(reason = %failure, "a re-read failed; it stays for the next tick");
                    drained.left = drained.left.saturating_add(1);
                }
            }
        }
        Ok(drained)
    }

    /// Reads again each due variable of `execution_id`.
    async fn execution(
        &self,
        execution_id: uuid::Uuid,
        key_id: uuid::Uuid,
        now: &jiff::ZonedDateTime,
    ) -> Result<usize, RereadsError> {
        let (key, _) = subject::with_ehr(self.store.pool(), key_id, &self.kek)
            .await?
            .ok_or(RereadsError::Missing("subject key"))?;
        let mut conn = self.store.pool().acquire().await?;
        let (hash, canonical) = library::definition_of(&mut conn, execution_id)
            .await?
            .ok_or(RereadsError::Missing("definition"))?;
        let plan: WorkPlan = serde_json::from_slice(&canonical).map_err(RereadsError::Plan)?;
        let watched = watched(&mut conn, &plan, &hash).await?;
        let due = watch::due(&mut conn, execution_id, now.timestamp()).await?;
        drop(conn);
        let empty = BTreeMap::new();
        let mut read = 0_usize;
        for entry in &due {
            let Some((variable, spec)) = watched.get(entry.variable.as_str()) else {
                return Err(RereadsError::Missing("watched variable"));
            };
            let maps = match &variable.populating_call {
                Call::QueryCall(call) => call.input_map.as_ref(),
                Call::SystemCall(_) => None,
            };
            if maps.is_some_and(|inputs| !inputs.is_empty()) {
                return Err(RereadsError::Inputs(entry.variable.clone()));
            }
            reread::reread(
                self.store.pool(),
                &self.cdr,
                &NoSystems,
                &Rereading {
                    execution_id,
                    due: entry,
                    variable,
                    spec,
                    artefact_hash: &hash,
                    inputs: &empty,
                    now,
                },
                Recording {
                    data_category: DATA_CATEGORY,
                    subject: Some(&key),
                    service: Some(&self.client_id),
                    keyring: None,
                },
            )
            .await
            .map_err(|error| RereadsError::Read {
                variable: entry.variable.clone(),
                cause: Box::new(error),
            })?;
            read = read.saturating_add(1);
        }
        Ok(read)
    }
}

/// A watched variable as its definition states it, with its compiled
/// requirements.
type Watched<'p> = (&'p ExternalVariable, WatchSpec);

/// Each watched variable of `plan` by name, with its requirements compiled
/// against the OPTs the approval of the definition `hash` names.
async fn watched<'p>(
    conn: &mut sqlx::PgConnection,
    plan: &'p WorkPlan,
    hash: &[u8; 32],
) -> Result<BTreeMap<&'p str, Watched<'p>>, RereadsError> {
    let hashes = library::approved_templates(conn, hash)
        .await?
        .ok_or(RereadsError::Missing("approval"))?;
    let served = library::templates(conn, &hashes)
        .await?
        .ok_or(RereadsError::Missing("OPT"))?;
    let mut parsed = Vec::with_capacity(served.len());
    for (_, content) in &served {
        let text = std::str::from_utf8(content)
            .map_err(|error| RereadsError::Template(Box::new(error)))?;
        parsed.push(
            openehr_its::opt14::from_xml(text)
                .map_err(|error| RereadsError::Template(Box::new(error)))?,
        );
    }
    let templates =
        Templates::new(parsed).map_err(|error| RereadsError::Template(Box::new(error)))?;
    let context = plan.context.as_deref().unwrap_or_default();
    let compiled = specs(
        context,
        openehr_rm::Generation::V1_2,
        &templates,
        "/context",
    )
    .map_err(RereadsError::Spec)?;
    let mut watched = BTreeMap::new();
    for spec in compiled {
        let variable = context.iter().find_map(|variable| match variable {
            ContextVariable::ExternalVariable(variable) if variable.name == spec.variable() => {
                Some(&**variable)
            }
            _ => None,
        });
        if let Some(variable) = variable {
            watched.insert(variable.name.as_str(), (variable, spec));
        }
    }
    Ok(watched)
}
