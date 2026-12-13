// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Group executions and holds on the ITS-REST binding.
//!
//! A group execution is read at `/group_execution/{uid}` with its scope's
//! row version in its entity tag, which `add_discretionary_item` names in
//! `If-Match` (`docs/architecture.md` section 7.4). A hold is read at
//! `/hold/{uid}` and acknowledged by a `POST` to its acknowledgements
//! (PROC 2.0.0 draft, "REST binding (ITS)"). An addition's requester holds
//! the `PERFORMER_SPEC` roles their token's role claims map to and is the
//! group's performer when they perform its task plan execution; a hold is
//! answered by the task's owner or a caller with the `assigner` role
//! claim.

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::HeaderMap;
use axum::response::Response;
use ferrotask_engine::execution::Act;
use ferrotask_engine::group::discretionary::{self, AdditionRefusal, Performs, Requester};
use ferrotask_engine::moves::hold::HoldRefusal;
use ferrotask_engine::phase;
use ferrotask_store::acknowledge::{self, AcknowledgeError, Acknowledging};
use ferrotask_store::execution::{self, Stored};
use ferrotask_store::executor::{self, Addition, ExecutorError};
use ferrotask_store::library;
use ferrotask_store::moves;
use ferrotask_store::scope::{self, ScopeError};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::transition::Recording;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_group::TaskGroup;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::hold::Hold;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_proc::draft::proc_2_0::history::structure_event_kind::StructureEventKind;
use serde::Deserialize;
use uuid::Uuid;

use crate::api::binding::{self, Created, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::executions::{appended, caller, head, work_plan};
use crate::api::tasks::EventIdentifier;
use crate::api::{Api, DATA_CATEGORY, Principal, Shared, executor_error, not_found, uid};
use crate::settings::rights::Role;

/// A group execution as a route reads it, with its key and its scope's row
/// version.
pub(crate) struct GroupRead {
    pub(crate) group: Stored<ItemExecution>,
    pub(crate) key: Option<SubjectKey>,
    pub(crate) scope_version: i64,
}

impl Api {
    /// The key of the item execution `item`, when the caller reads the EHR
    /// it is sealed under.
    pub(crate) async fn item_key_of(
        &self,
        principal: &Principal,
        item: Uuid,
    ) -> Result<Option<SubjectKey>, ApiError> {
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let key_id = execution::item_key(&mut conn, item)
            .await
            .map_err(|error| match error {
                execution::ExecutionError::Unknown => not_found(),
                error => ApiError::store(&error),
            })?;
        drop(conn);
        match key_id {
            Some(key_id) => Ok(Some(self.readable_key(principal, key_id).await?)),
            None => Ok(None),
        }
    }

    /// The group execution `group_id` with its scope's row version.
    pub(crate) async fn group(
        &self,
        principal: &Principal,
        group_id: Uuid,
    ) -> Result<GroupRead, ApiError> {
        let key = self.item_key_of(principal, group_id).await?;
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let group = execution::item(&mut conn, group_id, key.as_ref())
            .await
            .map_err(|error| ApiError::store(&error))?;
        if !matches!(group.record, ItemExecution::GroupExecution(_)) {
            return Err(not_found());
        }
        let scope_version = scope::live_of(&mut conn, group.execution_id, group_id)
            .await
            .map_err(|error| ApiError::store(&error))?
            .map_or(0, |row| row.row_version);
        drop(conn);
        self.authorise_execution(principal, group.execution_id, key.as_ref())
            .await?;
        Ok(GroupRead {
            group,
            key,
            scope_version,
        })
    }

    /// The hold `hold_id`, when the caller reads its task's EHR, with the
    /// key its task opens under.
    async fn hold(
        &self,
        principal: &Principal,
        hold_id: Uuid,
    ) -> Result<(Stored<Hold>, Option<SubjectKey>), ApiError> {
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let hold = moves::hold(&mut conn, &hold_id.to_string())
            .await
            .map_err(|error| ApiError::store(&error))?
            .ok_or_else(not_found)?;
        drop(conn);
        let task_id =
            Uuid::try_parse(hold.record.task_execution.value()).map_err(|_not_uuid| not_found())?;
        let key = self.item_key_of(principal, task_id).await?;
        self.authorise_execution(principal, hold.execution_id, key.as_ref())
            .await?;
        Ok((hold, key))
    }
}

/// `GET /group_execution/{uid}`: the group execution with its scope's row
/// version in its entity tag.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such group or one the caller may not read,
/// [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn get_group(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let group_id = uid(&text)?;
    let read = api.group(&principal, group_id).await?;
    let tag = Tag::new(group_id, read.scope_version);
    Ok(binding::read(&read.group.record, Some(&tag)))
}

/// An `add_discretionary_item`: the id of the offered item.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddItem {
    /// The `id` of the discretionary item's plan item.
    pub item_id: String,
}

fn addition_refused(error: ExecutorError) -> ApiError {
    match error {
        ExecutorError::Scope(ScopeError::Conflict { .. }) => {
            ApiError::new(proc::STALE, "the group changed since it was read")
        }
        ExecutorError::Scope(refusal @ ScopeError::Left) => {
            ApiError::new(proc::STATE, refusal.to_string())
        }
        ExecutorError::Addition(refusal @ AdditionRefusal::NotAuthorised) => {
            ApiError::new(proc::CAUSE, refusal.to_string())
        }
        ExecutorError::Addition(refusal @ AdditionRefusal::LimitReached(_)) => {
            ApiError::new(proc::MAX, refusal.to_string())
        }
        ExecutorError::Addition(refusal @ AdditionRefusal::GroupEnded) => {
            ApiError::new(proc::STATE, refusal.to_string())
        }
        ExecutorError::Addition(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
        ExecutorError::Applicability(refusal) => {
            ApiError::new(proc::PARAMETER, refusal.to_string())
        }
        error => executor_error(error),
    }
}

/// The work plan the execution `execution_id` runs.
async fn offered(api: &Api, execution_id: Uuid) -> Result<WorkPlan, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let (_, canonical) = library::definition_of(&mut conn, execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(not_found)?;
    work_plan(&canonical)
}

/// `POST /group_execution/{uid}/discretionary_item`:
/// `add_discretionary_item` at the scope version `If-Match` names,
/// answered with its `discretionary_added` event.
///
/// # Errors
///
/// [`proc::IF_MATCH`], [`proc::STALE`], [`proc::NOT_FOUND`],
/// [`proc::FORBIDDEN`] for a caller who may not add the item,
/// [`proc::STATE`] for an ended group or an item added as often as it may
/// be, [`proc::PARAMETER`] for an item the group does not offer or whose
/// `applicability` is not true, and [`proc::UNAVAILABLE`].
pub async fn add_discretionary_item(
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
    let body: AddItem = binding::json(&body)?;
    let ItemExecution::GroupExecution(group) = &read.group.record else {
        return Err(not_found());
    };
    let execution_id = read.group.execution_id;
    let plan = offered(&api, execution_id).await?;
    let Some(definition) = task_group(&plan, &group.item_id) else {
        return Err(ApiError::new(
            proc::OFFERED,
            "only a task group takes a discretionary item",
        ));
    };
    let offer = definition
        .discretionary_items
        .iter()
        .flatten()
        .find(|offer| discretionary::item_id(&offer.item) == body.item_id)
        .ok_or_else(|| {
            ApiError::new(
                proc::OFFERED,
                "the group offers no discretionary item with this id",
            )
        })?;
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
    let performs_group = plans
        .iter()
        .find(|stored| stored.record.uid == group.plan_execution)
        .and_then(|stored| stored.record.performer.as_deref())
        .filter(|performer| **performer == principal.actor)
        .map_or(Performs::Other, |_| Performs::Group);
    let from = head(&api, execution_id).await?;
    let (at, who) = (api.now().await?, caller(&principal));
    executor::add_discretionary(
        api.store.pool(),
        Addition {
            group: group_id,
            ordering: &definition.ordering,
            offer,
            scope_version: read.scope_version,
            requester: Requester {
                roles: &principal.roles,
                performs_group,
            },
            act: Act {
                caller: &who,
                at: &at,
                reason: None,
            },
        },
        Recording {
            data_category: DATA_CATEGORY,
            subject: read.key.as_ref(),
            service: Some(api.service.client_id()),
            keyring: Some(&api.keyring),
        },
    )
    .await
    .map_err(addition_refused)?;
    let kind = StructureEventKind::DiscretionaryAdded;
    let sequence = structure_event(&api, execution_id, from, read.key.as_ref(), &kind).await?;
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

/// The `TASK_GROUP` `id` of `plan`: a task plan's body or a group among
/// its members.
fn task_group<'a>(plan: &'a WorkPlan, id: &str) -> Option<&'a TaskGroup> {
    plan.plans
        .iter()
        .find(|spec| spec.body.id == id)
        .map(|spec| spec.body.as_ref())
        .or_else(|| match phase::plan_item(plan, id) {
            Some(PlanItem::TaskGroup(group)) => Some(group),
            _ => None,
        })
}

/// The sequence of the first `STRUCTURE_EVENT` of `kind` appended after
/// `from`.
async fn structure_event(
    api: &Api,
    execution_id: Uuid,
    from: i64,
    key: Option<&SubjectKey>,
    kind: &StructureEventKind,
) -> Result<i64, ApiError> {
    appended(
        api,
        execution_id,
        from,
        "STRUCTURE_EVENT",
        key,
        |event| matches!(event, ExecutionEvent::StructureEvent(event) if &event.kind == kind),
    )
    .await?
    .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the operation recorded no event"))
}

/// `GET /hold/{uid}`: the hold with its entity tag.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such hold or one whose task the caller may not
/// read, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn get_hold(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let hold_id = uid(&text)?;
    let (hold, _) = api.hold(&principal, hold_id).await?;
    let tag = Tag::new(hold_id, hold.row_version);
    Ok(binding::read(&hold.record, Some(&tag)))
}

/// An `acknowledge_hold`: `{}` or a comment the event carries.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acknowledgement {
    /// The answerer's comment.
    pub comment: Option<String>,
}

fn acknowledge_refused(error: AcknowledgeError) -> ApiError {
    match error {
        AcknowledgeError::NotFound => not_found(),
        AcknowledgeError::Refused(refusal @ HoldRefusal::NotEntitled) => {
            ApiError::new(proc::DECIDER, refusal.to_string())
        }
        AcknowledgeError::Refused(refusal @ HoldRefusal::NotOpen(_)) => {
            ApiError::new(proc::NOT_OPEN, refusal.to_string())
        }
        AcknowledgeError::Refused(refusal) => ApiError::new(proc::STATE, refusal.to_string()),
        AcknowledgeError::Conflict => ApiError::new(
            proc::STALE,
            "the hold or its task changed under the acknowledgement",
        ),
        error => ApiError::store(&error),
    }
}

/// `POST /hold/{uid}/acknowledgement`: `acknowledge_hold` at the hold's
/// entity tag `If-Match` names, answered with its `hold_acknowledged`
/// event.
///
/// # Errors
///
/// [`proc::IF_MATCH`], [`proc::STALE`], [`proc::NOT_FOUND`],
/// [`proc::FORBIDDEN`] for a caller who may not answer it, [`proc::STATE`]
/// for a hold that is not open, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn acknowledge_hold(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let hold_id = uid(&text)?;
    let answer: Acknowledgement = if body.is_empty() {
        Acknowledgement { comment: None }
    } else {
        binding::json(&body)?
    };
    let (hold, key) = api.hold(&principal, hold_id).await?;
    Tag::new(hold_id, hold.row_version).check(&headers)?;
    let execution_id = hold.execution_id;
    let from = head(&api, execution_id).await?;
    let now = api
        .now()
        .await?
        .value
        .parse::<jiff::Timestamp>()
        .map_err(|error| ApiError::store(&error))?
        .to_zoned_datetime(jiff::tz::TimeZone::UTC);
    acknowledge::acknowledge(
        api.store.pool(),
        api.service.cdr(),
        Acknowledging {
            hold: &hold_id.to_string(),
            actor: &principal.actor,
            may_reassign: principal.person.holds(Role::Assigner),
            now: &now,
            comment: answer.comment.as_deref(),
        },
        Recording {
            data_category: DATA_CATEGORY,
            subject: key.as_ref(),
            service: Some(api.service.client_id()),
            keyring: Some(&api.keyring),
        },
    )
    .await
    .map_err(acknowledge_refused)?;
    let kind = StructureEventKind::HoldAcknowledged;
    let sequence = structure_event(&api, execution_id, from, key.as_ref(), &kind).await?;
    let (after, _) = api.hold(&principal, hold_id).await?;
    Ok(Created {
        location: format!("/work_plan_execution/{execution_id}/history/{sequence}"),
        tag: Some(Tag::new(hold_id, after.row_version)),
        identifier: EventIdentifier {
            work_plan_execution: execution_id.to_string(),
            sequence,
        },
        representation: after.record,
    }
    .answer(Prefer::of(&headers)))
}
