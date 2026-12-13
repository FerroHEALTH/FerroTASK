// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Proposals and branch choices on the ITS-REST binding.
//!
//! A proposal is read at `/proposal/{uid}` and decided by a `POST` of an
//! `UPDATE_PROPOSAL_DECISION` to `/proposal/{uid}/decision`
//! (`confirm_move`, `reject_move`); a choice group takes `choose_branch` by
//! a `POST` of an `UPDATE_BRANCH_CHOICE` to
//! `/group_execution/{uid}/branch_choice` at its scope's entity tag (PROC
//! 2.0.0 draft, "REST binding (ITS)", rule R1; "Who may decide a
//! proposal"). A caller decides as a performer when they own the target
//! task or their role claims match its `PERFORMER_SPEC`, and, for a group,
//! when they perform its task plan execution. FerroTASK configures no
//! deployment role for confirming automated moves, so no caller decides by
//! that role.

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::HeaderMap;
use axum::response::Response;
use ferrotask_engine::allocation::Match;
use ferrotask_engine::group::choice::OverrideRefusal;
use ferrotask_engine::moves::proposal::{Decider, ProposalRefusal};
use ferrotask_engine::perform;
use ferrotask_engine::phase;
use ferrotask_engine::worklist;
use ferrotask_store::choice::{self, Choosing, Deciding};
use ferrotask_store::execution::{self, Stored};
use ferrotask_store::executor::ExecutorError;
use ferrotask_store::moves::{self, MoveError};
use ferrotask_store::scope::ScopeError;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::transition::Recording;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::proposal::Proposal;
use openehr_proc::draft::proc_2_0::execution::proposal_state::ProposalState;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde::Deserialize;
use uuid::Uuid;

use crate::api::binding::{self, Created, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::executions::{appended, head};
use crate::api::task_ops::matches;
use crate::api::tasks::EventIdentifier;
use crate::api::{Api, DATA_CATEGORY, Principal, Shared, executor_error, not_found, uid};

/// How an act on the record sealed under `key` is recorded.
fn transition_recording<'a>(api: &'a Api, key: Option<&'a SubjectKey>) -> Recording<'a> {
    Recording {
        data_category: DATA_CATEGORY,
        subject: key,
        service: Some(api.service.client_id()),
        keyring: Some(&api.keyring),
    }
}

/// An `UPDATE_PROPOSAL_DECISION`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateProposalDecision {
    /// `confirmed` or `rejected` (`Inv_decision_state`).
    pub state: ProposalState,
    /// The coded reason.
    pub reason: Option<DvCodedText>,
}

/// An `UPDATE_BRANCH_CHOICE`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateBranchChoice {
    /// The branch chosen.
    pub branch_id: String,
    /// The coded reason.
    pub reason: Option<DvCodedText>,
}

impl Api {
    /// The proposal `proposal_id`, when the caller reads its execution and
    /// its target, with the key its target opens under.
    async fn proposal(
        &self,
        principal: &Principal,
        proposal_id: Uuid,
    ) -> Result<(Stored<Proposal>, Option<SubjectKey>), ApiError> {
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let stored = moves::proposal(&mut conn, &proposal_id.to_string())
            .await
            .map_err(|error| ApiError::store(&error))?
            .ok_or_else(not_found)?;
        drop(conn);
        let key = match Uuid::try_parse(stored.record.target.value()) {
            Ok(target) => match self.item_key_of(principal, target).await {
                Ok(key) => key,
                Err(_not_an_item) => self.execution_key(principal, stored.execution_id).await?,
            },
            Err(_not_a_uuid) => self.execution_key(principal, stored.execution_id).await?,
        };
        self.authorise_execution(principal, stored.execution_id, key.as_ref())
            .await?;
        Ok((stored, key))
    }

    /// Who the caller is to the proposal's target: its performer, or no
    /// one entitled.
    async fn decider(
        &self,
        principal: &Principal,
        proposal: &Proposal,
        execution_id: Uuid,
        key: Option<&SubjectKey>,
    ) -> Result<Decider, ApiError> {
        let Ok(target) = Uuid::try_parse(proposal.target.value()) else {
            return Ok(Decider::Unentitled);
        };
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let item = execution::item(&mut conn, target, key)
            .await
            .map_err(|error| ApiError::store(&error))?;
        let plans = execution::plans(&mut conn, execution_id)
            .await
            .map_err(|error| ApiError::store(&error))?;
        drop(conn);
        let running = self.running(execution_id, None).await?;
        let performs = match &item.record {
            ItemExecution::TaskExecution(task) => {
                let spec = phase::plan_item(&running.plan, &task.item_id).and_then(|item| {
                    worklist::performer(item, perform::refined(item, &running.refined))
                });
                task.owner
                    .as_deref()
                    .is_some_and(|owner| *owner == principal.actor)
                    || (task.owner.is_none() && matches(spec, &principal.roles) == Match::Matches)
            }
            ItemExecution::GroupExecution(group) => plans
                .iter()
                .find(|stored| stored.record.uid == group.plan_execution)
                .is_some_and(|stored| {
                    if let Some(performer) = stored.record.performer.as_deref() {
                        return *performer == principal.actor;
                    }
                    let spec = running
                        .plan
                        .plans
                        .iter()
                        .find(|plan| plan.id == stored.record.plan_id)
                        .and_then(|plan| plan.performer.as_ref());
                    matches(spec, &principal.roles) == Match::Matches
                }),
        };
        Ok(if performs {
            Decider::Performer
        } else {
            Decider::Unentitled
        })
    }
}

/// `GET /proposal/{uid}`: the proposal with its entity tag.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such proposal or one the caller may not read,
/// [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn get_proposal(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let proposal_id = uid(&text)?;
    let (stored, _) = api.proposal(&principal, proposal_id).await?;
    let tag = Tag::new(proposal_id, stored.row_version);
    Ok(binding::read(&stored.record, Some(&tag)))
}

/// The draft's code for a refused decision or choice.
fn refused(error: ExecutorError) -> ApiError {
    match error {
        ExecutorError::Proposal(refusal @ ProposalRefusal::NotPending(_)) => {
            ApiError::new(proc::NOT_PENDING, refusal.to_string())
        }
        ExecutorError::Proposal(refusal @ ProposalRefusal::NotEntitled) => {
            ApiError::new(proc::DECIDER, refusal.to_string())
        }
        ExecutorError::Proposal(refusal) => ApiError::new(proc::STATE, refusal.to_string()),
        ExecutorError::Override(refusal @ OverrideRefusal::NoReason) => {
            ApiError::new(proc::PARAMETER, refusal.to_string())
        }
        ExecutorError::Override(OverrideRefusal::Choice(refusal))
        | ExecutorError::Choice(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
        ExecutorError::Override(refusal) => ApiError::new(proc::STATE, refusal.to_string()),
        ExecutorError::Scope(ScopeError::Conflict { .. }) => {
            ApiError::new(proc::STALE, "the group changed since it was read")
        }
        ExecutorError::Scope(refusal @ ScopeError::Left) => {
            ApiError::new(proc::STATE, refusal.to_string())
        }
        ExecutorError::NotAGroup => not_found(),
        ExecutorError::Hold(error) => match *error {
            MoveError::NotFound => not_found(),
            MoveError::Conflict { .. } => {
                ApiError::new(proc::STALE, "the proposal changed since it was read")
            }
            error => ApiError::store(&error),
        },
        error => executor_error(error),
    }
}

/// The sequence of the first `STRUCTURE_EVENT` of `kind` appended after
/// `from`.
async fn structure_event(
    api: &Api,
    execution_id: Uuid,
    from: i64,
    key: Option<&SubjectKey>,
    kinds: &[StructureEventKind],
) -> Result<i64, ApiError> {
    appended(api, execution_id, from, "STRUCTURE_EVENT", key, |event| {
        matches!(event, ExecutionEvent::StructureEvent(event) if kinds.contains(&event.kind))
    })
    .await?
    .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the operation recorded no event"))
}

/// The instant of the act on the database clock, in UTC.
async fn now(api: &Api) -> Result<jiff::ZonedDateTime, ApiError> {
    Ok(api
        .now()
        .await?
        .value
        .parse::<jiff::Timestamp>()
        .map_err(|error| ApiError::store(&error))?
        .to_zoned_datetime(jiff::tz::TimeZone::UTC))
}

/// `POST /proposal/{uid}/decision`: `confirm_move` or `reject_move` at the
/// proposal's entity tag `If-Match` names, answered with its
/// `proposal_confirmed` or `proposal_rejected` event.
///
/// # Errors
///
/// [`proc::IF_MATCH`], [`proc::STALE`], [`proc::NOT_FOUND`],
/// [`proc::PARAMETER`] for a state other than `confirmed` or `rejected`,
/// [`proc::DECIDER`] for a caller who may not decide it,
/// [`proc::NOT_PENDING`] for a decided or withdrawn proposal,
/// [`proc::STATE`] for a move the target's state no longer admits,
/// [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn decide(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let proposal_id = uid(&text)?;
    let (stored, key) = api.proposal(&principal, proposal_id).await?;
    Tag::new(proposal_id, stored.row_version).check(&headers)?;
    let body: UpdateProposalDecision = binding::json(&body)?;
    let execution_id = stored.execution_id;
    let decider = api
        .decider(&principal, &stored.record, execution_id, key.as_ref())
        .await?;
    let from = head(&api, execution_id).await?;
    let now = now(&api).await?;
    let text_id = proposal_id.to_string();
    let deciding = Deciding {
        proposal: &text_id,
        decider,
        actor: &principal.actor,
        reason: body.reason.as_ref(),
        now: &now,
    };
    let recording = transition_recording(&api, key.as_ref());
    match body.state {
        ProposalState::Confirmed => {
            choice::confirm(api.store.pool(), api.service.cdr(), deciding, recording).await
        }
        ProposalState::Rejected => {
            choice::reject(api.store.pool(), api.service.cdr(), deciding, recording).await
        }
        _ => {
            return Err(ApiError::new(
                proc::PARAMETER,
                "a decision is confirmed or rejected (Inv_decision_state)",
            ));
        }
    }
    .map_err(refused)?;
    let sequence = structure_event(
        &api,
        execution_id,
        from,
        key.as_ref(),
        &[
            StructureEventKind::ProposalConfirmed,
            StructureEventKind::ProposalRejected,
        ],
    )
    .await?;
    let (after, _) = api.proposal(&principal, proposal_id).await?;
    Ok(Created {
        location: format!("/work_plan_execution/{execution_id}/history/{sequence}"),
        tag: Some(Tag::new(proposal_id, after.row_version)),
        identifier: EventIdentifier {
            work_plan_execution: execution_id.to_string(),
            sequence,
        },
        representation: after.record,
    }
    .answer(Prefer::of(&headers)))
}

/// `POST /group_execution/{uid}/branch_choice`: `choose_branch` at the
/// group's scope version `If-Match` names, answered with its
/// `branch_chosen` or `branch_overridden` event.
///
/// # Errors
///
/// [`proc::IF_MATCH`], [`proc::STALE`], [`proc::NOT_FOUND`] for no such
/// choice group, [`proc::CAUSE`] for a caller who does not perform the
/// group's task plan, [`proc::PARAMETER`] for an unknown branch or an
/// override with no reason it asks for, [`proc::STATE`] for an override
/// the group refuses or an ended group, [`proc::CDR`] and
/// [`proc::UNAVAILABLE`].
pub async fn choose_branch(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let group_id = uid(&text)?;
    let read = api.group(&principal, group_id).await?;
    Tag::new(group_id, read.scope_version).check(&headers)?;
    let body: UpdateBranchChoice = binding::json(&body)?;
    let ItemExecution::GroupExecution(group) = &read.group.record else {
        return Err(not_found());
    };
    let execution_id = read.group.execution_id;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let plans = execution::plans(&mut conn, execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    drop(conn);
    let performs = plans
        .iter()
        .find(|stored| stored.record.uid == group.plan_execution)
        .and_then(|stored| stored.record.performer.as_deref())
        .is_none_or(|performer| *performer == principal.actor);
    if !performs {
        return Err(ApiError::new(
            proc::CAUSE,
            "only the performer of the group's task plan chooses its branch",
        ));
    }
    let from = head(&api, execution_id).await?;
    let now = now(&api).await?;
    choice::choose_branch(
        api.store.pool(),
        api.service.cdr(),
        Choosing {
            group: group_id,
            scope_version: read.scope_version,
            branch: &body.branch_id,
            reason: body.reason.as_ref(),
            actor: &principal.actor,
            now: &now,
        },
        transition_recording(&api, read.key.as_ref()),
    )
    .await
    .map_err(refused)?;
    let sequence = structure_event(
        &api,
        execution_id,
        from,
        read.key.as_ref(),
        &[
            StructureEventKind::BranchChosen,
            StructureEventKind::BranchOverridden,
        ],
    )
    .await?;
    let after = api.group(&principal, group_id).await?;
    Ok(Created {
        location: format!("/work_plan_execution/{execution_id}/history/{sequence}"),
        tag: Some(Tag::new(group_id, after.scope_version)),
        identifier: EventIdentifier {
            work_plan_execution: execution_id.to_string(),
            sequence,
        },
        representation: after.group.record,
    }
    .answer(Prefer::of(&headers)))
}
