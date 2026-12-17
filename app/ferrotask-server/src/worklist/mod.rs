// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `query_worklist` of the PROC 2.0.0 draft ("Worklist operations", rule
//! W1) under the caller's own access (`docs/architecture.md` sections 7.7
//! and 11.3).
//!
//! [`query`] reads the tasks the caller may be offered from the store, in
//! the draft's order, a slice at a time: a task the caller owns or whose
//! `PERFORMER_SPEC` names a role they hold, through the role claims the
//! `roles` runtime setting maps ([`roles`]), that passes the
//! `WORKLIST_FILTER`. A caller whose token is confined to one EHR's
//! compartment is held to that EHR's subject keys, found by the EHR's
//! blind lookup index ([`Compartment`]). Only the subject keys of a slice's
//! tasks are opened, and the [`reads::Readable`] port asks the CDR under the
//! caller's own token whether the caller reads each of their EHRs, so a
//! task of an EHR the caller may not read is never shown (EHDS Art 8). A
//! page short of readable tasks is refilled from the next slice, at most
//! [`SLICES`] slices, and otherwise answers short with its continuation.
//! The total, counted only when asked for, counts the tasks the caller may
//! be offered before the CDR is asked, an upper bound.
//!
//! A pending proposal rests on the patient data its basis names, which a
//! background evaluation read under FerroTASK's service identity. It is
//! offered on its task only after the [`Recheck`] port reads that data
//! again under the caller's token and finds what the proposal was made
//! from; otherwise the entry carries no proposal, so the filter reveals no
//! restriction. [`CdrRecheck`] is that port over the caller's CDR port. No
//! specification governs the compartment or the re-check: our own design.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use ferrotask_engine::cdr::CdrPort;
use ferrotask_engine::system_call::{SystemAnswer, SystemCaller, SystemRequest};
use ferrotask_engine::worklist::{DEFAULT_STATES, Offered, Viewer};
use ferrotask_engine::{perform, phase};
use ferrotask_store::execution::{self, ExecutionError};
use ferrotask_store::hook;
use ferrotask_store::populate::{self, Populating};
use ferrotask_store::seal::{Kek, SubjectKey};
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use ferrotask_store::worklist::{self, Offering, OpenTask};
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
use uuid::Uuid;

use crate::worklist::reads::Readable;
use ferrotask_operator_api::settings::schema::PerformerRole;

pub mod reads;

/// The most slices one page reads before it answers short.
pub const SLICES: usize = 5;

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

/// Which records a caller may see beside their roles and ownership.
#[derive(Debug, Clone, Copy)]
pub enum Compartment<'a> {
    /// A caller not confined to one EHR.
    Every,
    /// A caller confined to one EHR's compartment: the blind lookup
    /// indexes of its EHR under every retained lookup key, `None` when the
    /// token names no EHR and so reaches no record.
    Ehr(Option<&'a [Vec<u8>]>),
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
    /// When the query asked for the count, every task the filter selects
    /// that the caller may be offered by role, ownership and compartment:
    /// an upper bound of the entries, which no CDR restriction lowers.
    pub total: Option<usize>,
    /// The tasks the earlier pages considered, the page's `offset`.
    pub offset: usize,
    /// Where the next page continues, `None` once no task follows.
    pub next: Option<Continuation>,
    /// The pending offers of accepted CDS Hooks suggestions' actions to the
    /// caller, each over an EHR the caller reads, oldest first
    /// (`docs/architecture.md` section 11.2).
    pub offers: Vec<hook::Offer>,
}

/// Where a worklist page continues: the place after the last task the
/// earlier pages considered, readable or not, and how many they considered
/// (PROC 2.0.0 draft, "REST binding (ITS)").
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Continuation {
    /// The place the next page starts after.
    pub after: worklist::Place,
    /// The tasks the earlier pages considered.
    pub considered: usize,
}

/// A `query_worklist` that gave no answer.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorklistError<R>
where
    R: std::error::Error + 'static,
{
    /// A re-check did not answer.
    #[error("a proposal's re-check under the caller's token did not answer")]
    Recheck(#[source] R),
    /// The CDR did not answer which EHRs the caller reads.
    #[error("the CDR did not answer which EHRs the caller reads")]
    Probe(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The store could not be read.
    #[error(transparent)]
    Store(#[from] worklist::WorklistError),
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
    /// Where the page continues, as an earlier page's [`Page::next`] names
    /// it; `None` for the first page.
    pub from: Option<Continuation>,
    /// The most entries the page holds.
    pub limit: usize,
    /// The caller's CDR subject, whom an accepted suggestion's actions are
    /// offered to.
    pub subject: &'a str,
    /// The key-encryption key the store's worklist indexes derive from.
    pub kek: &'a Kek,
    /// The records the caller may see beside their roles and ownership.
    pub compartment: Compartment<'a>,
    /// Whether the answer counts every entry the caller sees, which reads
    /// them all.
    pub count: bool,
}

/// Answers `query` over the store `pool` under the caller's own access.
///
/// The store reads the tasks the caller may be offered a slice at a time,
/// opening only the subject keys and records of the slice's tasks, and
/// `readable` keeps those of an EHR the caller's token reads; each pending
/// proposal on the page is offered only once `recheck` holds it. Beside
/// them stand the caller's pending offers of accepted CDS Hooks
/// suggestions' actions, held to the caller's compartment and to the EHRs
/// the caller reads.
///
/// # Errors
///
/// Returns [`WorklistError::Probe`] or [`WorklistError::Recheck`] when a
/// port did not answer, [`WorklistError::Offers`] when the offers do not
/// read, and [`WorklistError::Store`] when the store does not read, a key
/// does not open or a time is no instant. Nothing is answered in part.
pub async fn query<K: Readable, R: Recheck>(
    pool: &PgPool,
    readable: &K,
    recheck: &R,
    query: Query<'_>,
) -> Result<Page, WorklistError<R::Error>> {
    let states = query
        .filter
        .states
        .clone()
        .unwrap_or_else(|| DEFAULT_STATES.to_vec());
    let viewing = worklist::Viewing::new(query.kek, query.viewer.party, query.viewer.roles)?;
    let compartment = match query.compartment {
        Compartment::Every => None,
        Compartment::Ehr(None) => Some(Vec::new()),
        Compartment::Ehr(Some(indexes)) => Some(worklist::compartment(pool, indexes).await?),
    };
    let definitions = worklist::definitions(pool, &states).await?;
    let offered = hook::offers(pool, query.subject)
        .await
        .map_err(|error| WorklistError::Offers(Box::new(error)))?;
    let selection = |after, count| worklist::Selection {
        filter: query.filter,
        states: &states,
        viewing: &viewing,
        kek: query.kek,
        compartment: compartment.as_deref(),
        after,
        limit: query.limit,
        count,
    };
    let mut read = Read::default();
    let offset = query.from.map_or(0, |from| from.considered);
    let mut paged = Paged {
        entries: Vec::with_capacity(query.limit),
        after: query.from.map(|from| from.after),
        considered: offset,
        next: None,
    };
    let mut total = None;
    for slice in 0..SLICES {
        let page = worklist::page(
            pool,
            &definitions,
            &selection(paged.after, query.count && slice == 0),
        )
        .await?;
        if slice == 0 {
            total = page.total;
        }
        read.learn(readable, &page.ehrs).await?;
        let more = paged.take(&page, &read, query.limit, recheck).await?;
        if !more || slice + 1 == SLICES {
            if more {
                paged.next = paged.here();
            }
            break;
        }
    }
    let offers = offers_read(pool, readable, query.kek, offered, compartment.as_deref()).await?;
    Ok(Page {
        entries: paged.entries,
        total,
        offset,
        next: paged.next,
        offers,
    })
}

/// The entries a query has taken so far and where the next slice starts.
struct Paged {
    entries: Vec<WorklistEntry>,
    after: Option<worklist::Place>,
    considered: usize,
    next: Option<Continuation>,
}

impl Paged {
    /// The continuation after the last task considered so far.
    fn here(&self) -> Option<Continuation> {
        self.after.map(|after| Continuation {
            after,
            considered: self.considered,
        })
    }

    /// Takes the tasks of the slice `page` whose EHRs the caller reads, in
    /// order, until the page holds `limit` entries, and returns whether
    /// another slice is to be read.
    async fn take<R: Recheck>(
        &mut self,
        page: &worklist::Page,
        read: &Read,
        limit: usize,
        recheck: &R,
    ) -> Result<bool, WorklistError<R::Error>> {
        for (&(offering_at, index), &place) in page.order.iter().zip(&page.places) {
            if self.entries.len() == limit {
                self.next = self.here();
                return Ok(false);
            }
            self.after = Some(place);
            self.considered += 1;
            let (Some(offering), Some(open)) = (
                page.offerings.get(offering_at),
                page.offerings
                    .get(offering_at)
                    .and_then(|offering| offering.tasks.get(index)),
            ) else {
                continue;
            };
            if read.all([open.key_id, offering.key_id], &page.ehrs) {
                self.entries
                    .push(entry(offering, open, &page.keys, recheck).await?);
            }
        }
        let full = page.order.len() == limit;
        if full && self.entries.len() == limit {
            self.next = self.here();
            return Ok(false);
        }
        Ok(full)
    }
}

/// What one query learned of the EHRs the caller reads, so each EHR is
/// asked about once per request.
#[derive(Debug, Default)]
struct Read {
    ehrs: BTreeMap<String, bool>,
}

impl Read {
    /// Asks `readable` about each EHR of `ehrs` not asked about yet.
    async fn learn<K: Readable, E: std::error::Error + 'static>(
        &mut self,
        readable: &K,
        ehrs: &BTreeMap<Uuid, String>,
    ) -> Result<(), WorklistError<E>> {
        let new: BTreeSet<String> = ehrs
            .values()
            .filter(|ehr| !self.ehrs.contains_key(*ehr))
            .cloned()
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        let reads = readable
            .reads(new.clone())
            .await
            .map_err(|error| WorklistError::Probe(Box::new(error)))?;
        for ehr in new {
            let answer = reads.contains(&ehr);
            self.ehrs.insert(ehr, answer);
        }
        Ok(())
    }

    /// Whether the caller reads the EHR of every key of `keys` that seals
    /// something, by `ehrs`, the EHR of each opened key.
    fn all(&self, keys: [Option<Uuid>; 2], ehrs: &BTreeMap<Uuid, String>) -> bool {
        keys.into_iter().flatten().all(|key_id| {
            ehrs.get(&key_id)
                .and_then(|ehr| self.ehrs.get(ehr))
                .copied()
                .unwrap_or(false)
        })
    }
}

/// `offered`, held to `compartment` and to the EHRs `readable` finds the
/// caller reads.
async fn offers_read<K: Readable, E: std::error::Error + 'static>(
    pool: &PgPool,
    readable: &K,
    kek: &Kek,
    offered: Vec<hook::Offer>,
    compartment: Option<&[Uuid]>,
) -> Result<Vec<hook::Offer>, WorklistError<E>> {
    // NOTE: docs/architecture.md section 11.3: a compartment holds its caller to the offers over its own EHR, as it does the tasks.
    let offered: Vec<hook::Offer> = offered
        .into_iter()
        .filter(|offer| compartment.is_none_or(|keys| keys.contains(&offer.key_id)))
        .collect();
    if offered.is_empty() {
        return Ok(offered);
    }
    let key_ids: Vec<Uuid> = offered.iter().map(|offer| offer.key_id).collect();
    let ehrs: BTreeMap<Uuid, String> = subject::with_ehrs(pool, &key_ids, kek)
        .await
        .map_err(|error| WorklistError::Store(worklist::WorklistError::Subject(error)))?
        .into_iter()
        .map(|(key, ehr)| (key.key_id(), ehr))
        .collect();
    let mut read = Read::default();
    read.learn(readable, &ehrs).await?;
    Ok(offered
        .into_iter()
        .filter(|offer| read.all([Some(offer.key_id), None], &ehrs))
        .collect())
}

/// The `WORKLIST_ENTRY` of the task `open` of `offering`, with its pending
/// proposal once `recheck` holds a proposal that rests on patient data.
async fn entry<R: Recheck>(
    offering: &Offering,
    open: &OpenTask,
    keys: &BTreeMap<Uuid, SubjectKey>,
    recheck: &R,
) -> Result<WorklistEntry, WorklistError<R::Error>> {
    let task = &open.task;
    let item = phase::plan_item(&offering.definition, &task.item_id).ok_or(
        worklist::WorklistError::Execution(ExecutionError::Inconsistent),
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
/// `QUERY_CALL`, a variable a decision call or another call binds included,
/// cannot be read again under the caller's token, and its proposal does not
/// hold.
#[derive(Debug)]
pub struct CdrRecheck<'a, C> {
    /// The store.
    pub pool: &'a PgPool,
    /// The CDR port acting for the caller.
    pub cdr: &'a C,
    /// The instant of the query.
    pub now: &'a ZonedDateTime,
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
            let Call::QueryCall(_) = &variable.populating_call else {
                return Ok(false);
            };
            let read = populate::read_again(
                self.pool,
                self.cdr,
                &NoSystems,
                &Populating {
                    execution_id,
                    variable,
                    scope,
                    now: self.now,
                },
                Recording {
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
    use ferrotask_operator_api::settings::schema::PerformerRole;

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

    mod refused {
        #![expect(
            clippy::disallowed_types,
            reason = "the problem is read as JSON, the wire seam it is answered at"
        )]

        use axum::response::IntoResponse;
        use ferrotask_cdr::error::{CdrError, Operation, Refusal, RequestId};
        use ferrotask_store::populate;
        use http::StatusCode;
        use serde_json::Value;

        use super::super::reads::ProbeError;
        use super::super::{NoSystemCall, RecheckFailed, WorklistError};
        use crate::api::error::ApiError;

        type Failed = WorklistError<RecheckFailed>;

        async fn answered(error: &Failed) -> (StatusCode, Value) {
            let response = ApiError::failure(error).into_response();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            (status, serde_json::from_slice(&bytes).unwrap())
        }

        fn recheck(cause: populate::PopulateError<CdrError, NoSystemCall>) -> Failed {
            WorklistError::Recheck(RecheckFailed(Box::new(cause)))
        }

        #[tokio::test]
        async fn a_recheck_the_cdr_failed_answers_p_cdr_with_its_status_and_request_id() {
            let request_id = RequestId::random();
            let error = recheck(populate::PopulateError::Call(
                ferrotask_engine::populate::PopulateError::Query(CdrError::Failed {
                    operation: Operation::StoredQuery,
                    status: StatusCode::SERVICE_UNAVAILABLE,
                    request_id: request_id.clone(),
                }),
            ));
            let (status, body) = answered(&error).await;
            assert_eq!(StatusCode::BAD_GATEWAY, status);
            assert_eq!("P-CDR", body["codes"][0]["code"], "{body}");
            assert_eq!(503, body["upstream_status"], "{body}");
            assert_eq!(request_id.as_str(), body["cdr_request_id"], "{body}");
            assert!(body.get("refusal_class").is_none(), "{body}");
        }

        #[tokio::test]
        async fn a_probe_the_cdr_refused_answers_p_cdr_with_its_refusal_class() {
            let request_id = RequestId::random();
            let error: Failed =
                WorklistError::Probe(Box::new(ProbeError::Cdr(CdrError::Refused {
                    operation: Operation::ReadEhr,
                    status: StatusCode::FORBIDDEN,
                    class: Refusal::Forbidden,
                    request_id: request_id.clone(),
                })));
            let (status, body) = answered(&error).await;
            assert_eq!(StatusCode::BAD_GATEWAY, status);
            assert_eq!("P-CDR", body["codes"][0]["code"], "{body}");
            assert_eq!(403, body["upstream_status"], "{body}");
            assert_eq!("Forbidden", body["refusal_class"], "{body}");
            assert_eq!(request_id.as_str(), body["cdr_request_id"], "{body}");
        }

        #[tokio::test]
        async fn a_probe_that_never_reached_the_cdr_answers_p_cdr_with_its_request_id() {
            let request_id = RequestId::random();
            let error: Failed =
                WorklistError::Probe(Box::new(ProbeError::Cdr(CdrError::Unreachable {
                    operation: Operation::ReadEhr,
                    request_id: request_id.clone(),
                })));
            let (status, body) = answered(&error).await;
            assert_eq!(StatusCode::BAD_GATEWAY, status);
            assert_eq!("P-CDR", body["codes"][0]["code"], "{body}");
            assert!(body.get("upstream_status").is_none(), "{body}");
            assert_eq!(request_id.as_str(), body["cdr_request_id"], "{body}");
        }

        #[tokio::test]
        async fn a_probe_the_token_exchange_stopped_answers_the_exchange_refusal() {
            let refusal = std::sync::Arc::new(ferrotask_cdr::onward::OnwardRefusal::ForeignIssuer);
            let error: Failed = WorklistError::Probe(Box::new(refusal));
            let (status, body) = answered(&error).await;
            assert_eq!(StatusCode::FORBIDDEN, status);
            assert_eq!("P-FORBIDDEN", body["codes"][0]["code"], "{body}");
        }

        #[tokio::test]
        async fn a_store_failure_answers_p_unavailable() {
            let error: Failed = WorklistError::Store(
                ferrotask_store::worklist::WorklistError::Store(sqlx::Error::PoolTimedOut),
            );
            let (status, body) = answered(&error).await;
            assert_eq!(StatusCode::SERVICE_UNAVAILABLE, status);
            assert_eq!("P-UNAVAILABLE", body["codes"][0]["code"], "{body}");
            assert!(body.get("upstream_status").is_none(), "{body}");
            assert!(body.get("cdr_request_id").is_none(), "{body}");
        }

        #[tokio::test]
        async fn a_recheck_the_store_failed_answers_p_unavailable() {
            let error = recheck(populate::PopulateError::Store(sqlx::Error::PoolTimedOut));
            let (status, body) = answered(&error).await;
            assert_eq!(StatusCode::SERVICE_UNAVAILABLE, status);
            assert_eq!("P-UNAVAILABLE", body["codes"][0]["code"], "{body}");
        }
    }
}
