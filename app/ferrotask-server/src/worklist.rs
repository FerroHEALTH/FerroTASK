// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `query_worklist` of the PROC 2.0.0 draft ("Worklist operations", rule
//! W1) under the caller's own access (`docs/architecture.md` sections 7.7
//! and 11.3).
//!
//! [`query`] locates every execution with an open task before it opens a
//! record, asks the [`Readable`] port which of their EHRs the caller's own
//! token reads, and opens only those. A task the caller may not read is
//! never opened, so it changes no count, page or order: the filter, the
//! order and the page apply to the tasks that remain, and the total counts
//! only them (EHDS Art 8). Each remaining task is offered when the caller
//! owns it or holds a role its `PERFORMER_SPEC` names, through the role
//! claims the `roles` runtime setting maps ([`roles`]), and when it passes
//! the `WORKLIST_FILTER`.
//!
//! A pending proposal rests on the patient data its basis names, which a
//! background evaluation read under FerroTASK's service identity. It is
//! offered on its task only after the [`Recheck`] port reads that data
//! again under the caller's token and finds what the proposal was made
//! from; otherwise the entry carries no proposal, so the filter reveals no
//! restriction. [`CdrRecheck`] is that port over the caller's CDR port. No
//! specification governs the access probe or the re-check: our own design.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_engine::system_call::{SystemAnswer, SystemCaller, SystemRequest};
use ferrotask_engine::worklist::{DEFAULT_STATES, Offered, Viewer};
use ferrotask_engine::{perform, phase};
use ferrotask_store::execution::{self, ExecutionError};
use ferrotask_store::hook;
use ferrotask_store::populate::{self, Populating};
use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::subject::{self, SubjectError};
use ferrotask_store::transition::Recording;
use ferrotask_store::worklist::{self as store, Offering, OpenTask};
use jiff::ZonedDateTime;
use openehr_base::v1_3::base_types::identification::terminology_id::TerminologyId;
use openehr_proc::draft::proc_2_0::definition::call::Call;
use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::worklist_entry::WorklistEntry;
use openehr_proc::draft::proc_2_0::execution::worklist_filter::WorklistFilter;
use openehr_rm::v1_2::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use sqlx::PgPool;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::settings::schema::PerformerRole;

/// The `PERFORMER_SPEC` roles a caller holds: each mapped role whose claim
/// `holds` finds in the caller's token.
#[must_use]
pub fn roles(performers: &[PerformerRole], holds: impl Fn(&str) -> bool) -> Vec<DvCodedText> {
    performers
        .iter()
        .filter(|role| holds(&role.claim))
        .map(|role| DvCodedText {
            value: role.code.clone(),
            hyperlink: None,
            formatting: None,
            mappings: None,
            language: None,
            encoding: None,
            defining_code: CodePhrase {
                terminology_id: TerminologyId {
                    value: role.terminology.clone(),
                },
                code_string: role.code.clone(),
                preferred_term: None,
            },
        })
        .collect()
}

/// Which EHRs the caller's own token reads, by the subject keys that seal
/// their records.
pub trait Readable: Sync {
    /// A probe that did not answer.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Returns the key of each of `key_ids` whose EHR the caller reads,
    /// by key id; a key the caller may not use is left out.
    fn readable(
        &self,
        key_ids: BTreeSet<Uuid>,
    ) -> impl Future<Output = Result<BTreeMap<Uuid, SubjectKey>, Self::Error>> + Send;
}

/// The probes [`CdrReadable`] keeps in flight (`docs/architecture.md`
/// section 20, Q8).
pub const PROBES_IN_FLIGHT: usize = 8;

/// The probe over the caller's own CDR port.
///
/// Each key opens under the key-encryption key with the EHR it is the key
/// of, and the CDR is asked whether the caller reads that EHR,
/// [`PROBES_IN_FLIGHT`] at a time. A key an erasure deleted and an EHR the
/// CDR answers `404` for are left out alike.
#[derive(Debug)]
pub struct CdrReadable<'a, C> {
    /// The store.
    pub pool: &'a PgPool,
    /// The key-encryption key every subject key is wrapped under.
    pub kek: &'a Kek,
    /// The CDR port acting for the caller.
    pub cdr: &'a C,
}

/// A probe that did not answer.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProbeError<E: std::error::Error + 'static> {
    /// A subject key could not be opened.
    #[error("a subject key could not be opened")]
    Subject(#[source] SubjectError),
    /// The CDR did not answer whether the caller reads an EHR.
    #[error("the CDR did not answer whether the caller reads an EHR")]
    Cdr(#[source] E),
    /// A probe task stopped before it answered.
    #[error("a probe stopped before it answered")]
    Stopped(#[source] tokio::task::JoinError),
}

impl<C> Readable for CdrReadable<'_, C>
where
    C: CdrPort + Clone + Send + Sync + 'static,
    C::Error: Send + Sync,
{
    type Error = ProbeError<C::Error>;

    async fn readable(
        &self,
        key_ids: BTreeSet<Uuid>,
    ) -> Result<BTreeMap<Uuid, SubjectKey>, Self::Error> {
        let key_ids: Vec<Uuid> = key_ids.into_iter().collect();
        let mut opened = BTreeMap::new();
        let mut ehrs = Vec::with_capacity(key_ids.len());
        for (key, ehr) in subject::with_ehrs(self.pool, &key_ids, self.kek)
            .await
            .map_err(ProbeError::Subject)?
        {
            let key_id = key.key_id();
            opened.insert(key_id, key);
            ehrs.push((key_id, EhrId::new(ehr)));
        }
        let mut read = BTreeSet::new();
        let mut running = JoinSet::new();
        for (key_id, ehr) in ehrs {
            if running.len() >= PROBES_IN_FLIGHT
                && let Some(done) = running.join_next().await
            {
                collect(done, &mut read)?;
            }
            let cdr = self.cdr.clone();
            running.spawn(async move { (key_id, cdr.reads_ehr(&ehr).await) });
        }
        while let Some(done) = running.join_next().await {
            collect(done, &mut read)?;
        }
        Ok(opened
            .into_iter()
            .filter(|(key_id, _)| read.contains(key_id))
            .collect())
    }
}

/// Keeps the key id of one probe that answered the caller reads its EHR.
fn collect<E: std::error::Error + 'static>(
    done: Result<(Uuid, Result<bool, E>), tokio::task::JoinError>,
    read: &mut BTreeSet<Uuid>,
) -> Result<(), ProbeError<E>> {
    let (key_id, answer) = done.map_err(ProbeError::Stopped)?;
    if answer.map_err(ProbeError::Cdr)? {
        read.insert(key_id);
    }
    Ok(())
}

/// Whether a pending proposal still rests on what the caller's own token
/// reads.
pub trait Recheck: Sync {
    /// A re-check that did not answer.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Returns whether `proposal` of `offering` passes the re-check under
    /// the caller's token, with `key` the subject key of its records.
    fn holds(
        &self,
        offering: &Offering,
        proposal: &Proposal,
        key: Option<&SubjectKey>,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;
}

/// One page of the worklist and the number of entries the caller may see.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The entries of the page, in the draft's order.
    pub entries: Vec<WorklistEntry>,
    /// Every entry the caller may see that the filter selects.
    pub total: usize,
    /// The pending offers of accepted CDS Hooks suggestions' actions to the
    /// caller, each over an EHR the caller reads, oldest first
    /// (`docs/architecture.md` section 11.2).
    pub offers: Vec<hook::Offer>,
}

/// A `query_worklist` that gave no answer.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorklistError<K, R>
where
    K: std::error::Error + 'static,
    R: std::error::Error + 'static,
{
    /// The access probe did not answer.
    #[error("the CDR did not answer which EHRs the caller reads")]
    Probe(#[source] K),
    /// A re-check did not answer.
    #[error("a proposal's re-check under the caller's token did not answer")]
    Recheck(#[source] R),
    /// The store could not be read.
    #[error(transparent)]
    Store(#[from] store::WorklistError),
    /// The offers of accepted suggestions' actions could not be read.
    #[error("the offers of accepted suggestions' actions could not be read")]
    Offers(#[source] Box<sqlx::Error>),
}

/// What one `query_worklist` asks.
#[derive(Debug, Clone, Copy)]
pub struct Query<'a> {
    /// The `WORKLIST_FILTER`.
    pub filter: &'a WorklistFilter,
    /// The caller.
    pub viewer: Viewer<'a>,
    /// The entries skipped before the page.
    pub offset: usize,
    /// The most entries the page holds.
    pub limit: usize,
    /// The caller's CDR subject, whom an accepted suggestion's actions are
    /// offered to.
    pub subject: &'a str,
    /// The key-encryption key the store's worklist indexes derive from.
    pub kek: &'a Kek,
}

/// Answers `query` over the store `pool` under the caller's own access.
///
/// Only the records of the page's tasks are opened, under the keys of the
/// EHRs `readable` finds the caller reads, and each pending proposal on
/// the page is offered only once `recheck` holds it.
///
/// The keys asked about are those of the tasks the caller sees by role or
/// ownership, and of their offers; the filter, the order, the count and the
/// page apply in the store to the tasks under the keys the caller reads.
/// Beside them stand the caller's pending offers of accepted CDS Hooks
/// suggestions' actions, each over an EHR the caller reads.
///
/// # Errors
///
/// Returns [`WorklistError::Probe`] or [`WorklistError::Recheck`] when a
/// port did not answer, [`WorklistError::Offers`] when the offers do not
/// read, and [`WorklistError::Store`] when the store does not read or a
/// time is no instant. Nothing is answered in part.
pub async fn query<K: Readable, R: Recheck>(
    pool: &PgPool,
    readable: &K,
    recheck: &R,
    query: Query<'_>,
) -> Result<Page, WorklistError<K::Error, R::Error>> {
    let states = query
        .filter
        .states
        .clone()
        .unwrap_or_else(|| DEFAULT_STATES.to_vec());
    let viewing = store::Viewing::new(query.kek, query.viewer.party, query.viewer.roles)?;
    let definitions = store::definitions(pool, &states).await?;
    let located = store::located(pool, &definitions, &states, &viewing).await?;
    let offered = hook::offers(pool, query.subject)
        .await
        .map_err(|error| WorklistError::Offers(Box::new(error)))?;
    let key_ids: BTreeSet<Uuid> = located
        .into_iter()
        .chain(offered.iter().filter_map(|offer| offer.key_id))
        .collect();
    let keys = readable
        .readable(key_ids)
        .await
        .map_err(WorklistError::Probe)?;
    let page = store::page(
        pool,
        &definitions,
        &store::Selection {
            filter: query.filter,
            states: &states,
            viewing: &viewing,
            kek: query.kek,
            keys: &keys,
            offset: query.offset,
            limit: query.limit,
        },
    )
    .await?;
    let mut entries = Vec::with_capacity(page.order.len());
    for &(at, index) in &page.order {
        let (Some(offering), Some(open)) = (
            page.offerings.get(at),
            page.offerings
                .get(at)
                .and_then(|offering| offering.tasks.get(index)),
        ) else {
            continue;
        };
        entries.push(entry(offering, open, &keys, recheck).await?);
    }
    // NOTE: docs/architecture.md section 11.3: an offer over an EHR the caller no longer reads is left out, as a task is.
    let offers = offered
        .into_iter()
        .filter(|offer| {
            offer
                .key_id
                .is_some_and(|key_id| keys.contains_key(&key_id))
        })
        .collect();
    Ok(Page {
        entries,
        total: page.total,
        offers,
    })
}

/// The `WORKLIST_ENTRY` of the task `open` of `offering`, with its pending
/// proposal once `recheck` holds a proposal that rests on patient data.
async fn entry<K: std::error::Error + 'static, R: Recheck>(
    offering: &Offering,
    open: &OpenTask,
    keys: &BTreeMap<Uuid, SubjectKey>,
    recheck: &R,
) -> Result<WorklistEntry, WorklistError<K, R::Error>> {
    let task = &open.task;
    let item = phase::plan_item(&offering.definition, &task.item_id).ok_or(
        store::WorklistError::Execution(ExecutionError::Inconsistent),
    )?;
    let refined = perform::refined(item, &offering.task_definitions);
    let proposal = offering
        .proposals
        .iter()
        .find(|proposal| proposal.target == task.uid);
    let pending = match proposal {
        Some(proposal) if rests_on_patient_data(proposal) => {
            let key = open
                .key_id
                .or(offering.key_id)
                .and_then(|key_id| keys.get(&key_id));
            recheck
                .holds(offering, proposal, key)
                .await
                .map_err(WorklistError::Recheck)?
                .then_some(&proposal.uid)
        }
        Some(proposal) => Some(&proposal.uid),
        None => None,
    };
    let hold = offering
        .holds
        .iter()
        .find(|hold| hold.task_execution == task.uid)
        .map(|hold| &hold.uid);
    Ok(Offered {
        task,
        execution: &offering.execution,
        item,
        refined,
        pending_proposal: pending,
        open_hold: hold,
    }
    .entry())
}

/// Whether `proposal` rests on patient-derived variables.
fn rests_on_patient_data(proposal: &Proposal) -> bool {
    proposal
        .basis
        .as_ref()
        .is_some_and(|basis| !basis.is_empty())
}

/// The system caller of a re-check: a re-check reads the CDR only, so it
/// calls no configured system.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSystems;

/// A re-check asked to call a configured system.
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("a worklist re-check calls no configured system")]
pub struct NoSystemCall;

impl SystemCaller for NoSystems {
    type Error = NoSystemCall;

    fn call(
        &self,
        _request: &SystemRequest,
    ) -> impl Future<Output = Result<SystemAnswer, Self::Error>> + Send {
        std::future::ready(Err(NoSystemCall))
    }
}

/// The re-check over the caller's own CDR port: each variable of a
/// proposal's basis is read again under the caller's token, and the
/// proposal holds when every one reads the value the store holds.
///
/// A basis variable that is no `EXTERNAL_VARIABLE` populated by a
/// `QUERY_CALL` with no `input_map`, a variable a decision call or another
/// call binds included, cannot be read again under the caller's token, and
/// its proposal does not hold.
#[derive(Debug)]
pub struct CdrRecheck<'a, C> {
    /// The store.
    pub pool: &'a PgPool,
    /// The CDR port acting for the caller.
    pub cdr: &'a C,
    /// The instant of the query.
    pub now: &'a ZonedDateTime,
    /// The data category a read follows.
    pub data_category: &'a str,
}

/// A re-check read that failed for a reason other than the caller's
/// access.
#[derive(Debug, thiserror::Error)]
#[error("a proposal's basis could not be read again")]
pub struct RecheckFailed(#[source] Box<dyn std::error::Error + Send + Sync>);

impl<C: CdrPort + Sync> Recheck for CdrRecheck<'_, C>
where
    C::Error: Send + Sync,
{
    type Error = RecheckFailed;

    async fn holds(
        &self,
        offering: &Offering,
        proposal: &Proposal,
        key: Option<&SubjectKey>,
    ) -> Result<bool, Self::Error> {
        let uid =
            |id: &openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId| {
                execution::uuid(id).map_err(|error| RecheckFailed(Box::new(error)))
            };
        let execution_id = uid(&offering.execution.uid)?;
        let scope = match offering.execution.subject_kind {
            SubjectKind::Individual => None,
            _ => Some(uid(&proposal.target)?),
        };
        let empty = BTreeMap::new();
        for name in proposal.basis.iter().flatten() {
            let variable = offering
                .definition
                .context
                .iter()
                .flatten()
                .find_map(|variable| match variable {
                    ContextVariable::ExternalVariable(variable) if variable.name == *name => {
                        Some(variable)
                    }
                    _ => None,
                });
            let Some(variable) = variable else {
                return Ok(false);
            };
            let Call::QueryCall(call) = &variable.populating_call else {
                return Ok(false);
            };
            if call
                .input_map
                .as_ref()
                .is_some_and(|inputs| !inputs.is_empty())
            {
                return Ok(false);
            }
            let read = populate::read_again(
                self.pool,
                self.cdr,
                &NoSystems,
                &Populating {
                    execution_id,
                    variable,
                    scope,
                    inputs: &empty,
                    now: self.now,
                },
                Recording {
                    data_category: self.data_category,
                    subject: key,
                    service: None,
                    keyring: None,
                },
            )
            .await;
            let read = read.map_err(|error| RecheckFailed(Box::new(error)))?;
            let same = read.stored.as_ref().is_some_and(|stored| {
                stored.state == read.fresh.state && stored.value == read.fresh.value
            });
            if !same {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::roles;
    use crate::settings::schema::PerformerRole;

    fn mapped(claim: &str, code: &str) -> PerformerRole {
        PerformerRole {
            claim: claim.to_owned(),
            terminology: "local".to_owned(),
            code: code.to_owned(),
        }
    }

    #[test]
    fn a_caller_holds_each_role_whose_claim_their_token_carries() {
        let performers = [
            mapped("ward-nurse", "nurse"),
            mapped("ward-doctor", "physician"),
            mapped("ward-nurse", "triage"),
        ];
        let held = roles(&performers, |claim| claim == "ward-nurse");
        let codes: Vec<_> = held
            .iter()
            .map(|role| {
                (
                    role.defining_code.terminology_id.value.as_str(),
                    role.defining_code.code_string.as_str(),
                )
            })
            .collect();
        assert_eq!(vec![("local", "nurse"), ("local", "triage")], codes);
        assert_eq!(0, roles(&performers, |_| false).len());
    }
}
