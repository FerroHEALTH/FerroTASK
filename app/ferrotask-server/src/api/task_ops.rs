// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task operations beside `transition` on the ITS-REST binding.
//!
//! They are `claim`, `release`, `assign` and `reassign` as a `POST` of an
//! `UPDATE_ALLOCATION` to the task's allocations, `retry` as a `POST` of a
//! task execution naming `retry_of`, and `set_priority` and
//! `set_business_status` as a `PUT` of the code to the task's `priority`
//! and `business_status`, with `DELETE` of `priority` clearing a
//! clinician's pin (PROC 2.0.0 draft, "REST binding (ITS)";
//! `docs/architecture.md` sections 7.7, 7.8 and 10.2). Each names the
//! task's entity tag in `If-Match`. The right to assign and reassign is the
//! `assigner` role claim; a caller matches a `PERFORMER_SPEC` by the roles
//! their token's role claims map to, and an assignee by the roles its
//! assigner states for it, since FerroTASK keeps no directory of people.

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ferrotask_engine::allocation::{Caller, Match, Operation, Refusal, Rights};
use ferrotask_engine::arm::events::{self, Poster};
use ferrotask_engine::execution::Act;
use ferrotask_engine::worklist::Priority;
use ferrotask_store::allocation::{self, AllocationError, Request};
use ferrotask_store::codes::{self, CodeError, Field, Setting};
use ferrotask_store::executor::{self, ExecutorError};
use ferrotask_store::journal::JournalError;
use ferrotask_store::priority::{self, PriorityError, Reset};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::transition::Recording;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::history::allocation_kind::AllocationKind;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::binding::{self, Created, Prefer, Return, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::executions::{appended, caller, head};
use crate::api::tasks::EventIdentifier;
use crate::api::{Api, DATA_CATEGORY, Principal, Shared, executor_error, not_found, uid};
use crate::settings::rights::Role;

impl Api {
    /// The recording of an act on a task sealed under `key`.
    fn task_recording<'a>(&'a self, key: Option<&'a SubjectKey>) -> Recording<'a> {
        Recording {
            data_category: DATA_CATEGORY,
            subject: key,
            service: Some(self.service.client_id()),
        }
    }

    /// The task `text` names at the entity tag `headers` names in
    /// `If-Match`, with its execution and key.
    async fn task_at(
        &self,
        principal: &Principal,
        text: &str,
        headers: &HeaderMap,
    ) -> Result<(Uuid, Uuid, i64, Option<SubjectKey>), ApiError> {
        binding::no_committer(headers)?;
        let task_id = uid(text)?;
        let (read, key) = self.task(principal, task_id).await?;
        crate::api::tasks::authorised(principal, &read)?;
        Tag::new(task_id, read.row_version).check(headers)?;
        Ok((task_id, read.execution_id, read.row_version, key))
    }
}

fn stale() -> ApiError {
    ApiError::new(proc::STALE, "the task changed since it was read")
}

/// An allocation, the binding's `UPDATE_ALLOCATION`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateAllocation {
    /// The allocation.
    pub kind: AllocationKind,
    /// The new owner, for `assigned` and `reassigned`.
    pub owner: Option<PartyProxy>,
    /// The `PERFORMER_SPEC` roles the assigner states the new owner holds.
    #[serde(default)]
    pub roles: Vec<DvCodedText>,
}

/// Whether a party holding `roles` matches `spec`: any party when the task
/// names none. A spec naming a `party` expression matches no one, since
/// FerroTASK evaluates none.
pub(crate) fn matches(spec: Option<&PerformerSpec>, roles: &[DvCodedText]) -> Match {
    let poster = Poster {
        roles,
        function: None,
        location: None,
        organisation: None,
        party: None,
    };
    if spec.is_none_or(|spec| events::admits(spec, &poster, None)) {
        Match::Matches
    } else {
        Match::DoesNotMatch
    }
}

pub(crate) fn allocation_refused(error: AllocationError) -> ApiError {
    match error {
        AllocationError::NotFound | AllocationError::NotATask => not_found(),
        AllocationError::Conflict { .. } => stale(),
        AllocationError::Refused(refusal @ Refusal::NotEntitled(_)) => {
            ApiError::new(proc::CAUSE, refusal.to_string())
        }
        AllocationError::Refused(refusal @ Refusal::NoMatch) => {
            ApiError::new(proc::PERFORMER, refusal.to_string())
        }
        AllocationError::Refused(
            refusal @ (Refusal::Owned | Refusal::Unowned | Refusal::SameOwner),
        ) => ApiError::new(proc::OWNER, refusal.to_string()),
        AllocationError::Refused(refusal) => ApiError::new(proc::STATE, refusal.to_string()),
        error => ApiError::store(&error),
    }
}

/// The instant `at` in UTC.
fn zoned(
    at: &openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime,
) -> Result<jiff::ZonedDateTime, ApiError> {
    Ok(at
        .value
        .parse::<jiff::Timestamp>()
        .map_err(|error| ApiError::store(&error))?
        .to_zoned_datetime(jiff::tz::TimeZone::UTC))
}

/// `POST /task_execution/{uid}/allocation`: `claim`, `release`, `assign` or
/// `reassign` as `kind` names, answered with the `ALLOCATION_EVENT`.
///
/// # Errors
///
/// [`proc::IF_MATCH`], [`proc::STALE`], [`proc::NOT_FOUND`],
/// [`proc::REQUEST`] for an owner given or missing against
/// `Inv_owner_by_kind`, [`proc::FORBIDDEN`] for a caller neither owner nor
/// entitled, [`proc::STATE`] for a move the task's state or owner refuses,
/// [`proc::PARAMETER`] for a party that does not match the task's
/// `PERFORMER_SPEC`, and [`proc::UNAVAILABLE`].
pub async fn allocate(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let (task_id, execution_id, expected, key) = api.task_at(&principal, &text, &headers).await?;
    let body: UpdateAllocation = binding::json(&body)?;
    let assigning = matches!(
        body.kind,
        AllocationKind::Assigned | AllocationKind::Reassigned
    );
    if assigning != body.owner.is_some() {
        return Err(ApiError::new(
            proc::REQUEST,
            "an owner is named exactly for assigned and reassigned (Inv_owner_by_kind)",
        ));
    }
    let assigner = principal.person.holds(Role::Assigner);
    let who = Caller::Person {
        party: principal.actor.clone(),
        rights: Rights {
            assign: assigner,
            reassign: assigner,
        },
    };
    let now = zoned(&api.now().await?)?;
    let lapse_after = api
        .cache
        .current()
        .map_err(|error| ApiError::store(&error))?
        .groups()
        .worklist
        .claim_lapse_minutes
        .map(|minutes| jiff::SignedDuration::from_mins(i64::from(minutes)));
    let from = head(&api, execution_id).await?;
    let (kind, owner, roles, mine) = (
        body.kind.clone(),
        body.owner,
        body.roles,
        principal.roles.clone(),
    );
    allocation::apply(
        api.store.pool(),
        task_id,
        expected,
        api.task_recording(key.as_ref()),
        Request {
            caller: &who,
            now: &now,
            lapse_after,
        },
        |_, spec| match (kind, owner) {
            (AllocationKind::Claimed, _) => Operation::Claim(matches(spec, &mine)),
            (AllocationKind::Assigned, Some(party)) => Operation::Assign {
                matches: matches(spec, &roles),
                party,
            },
            (AllocationKind::Reassigned, Some(party)) => Operation::Reassign {
                matches: matches(spec, &roles),
                party,
            },
            _ => Operation::Release,
        },
    )
    .await
    .map_err(allocation_refused)?;
    event(
        &api,
        execution_id,
        task_id,
        from,
        "ALLOCATION_EVENT",
        key.as_ref(),
        &headers,
    )
    .await
}

/// The `201` answer naming the first event of `kind` appended for the task
/// after `from`.
async fn event(
    api: &Api,
    execution_id: Uuid,
    task_id: Uuid,
    from: i64,
    kind: &str,
    key: Option<&SubjectKey>,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let sequence = appended(api, execution_id, from, kind, key, |event| {
        names_task(event, task_id)
    })
    .await?
    .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the operation recorded no event"))?;
    let after = executor::read_task(api.store.pool(), task_id, key)
        .await
        .map_err(executor_error)?;
    Ok(Created {
        location: format!("/work_plan_execution/{execution_id}/history/{sequence}"),
        tag: Some(Tag::new(task_id, after.row_version)),
        identifier: EventIdentifier {
            work_plan_execution: execution_id.to_string(),
            sequence,
        },
        representation: after.task,
    }
    .answer(Prefer::of(headers)))
}

/// Whether `event` names the task execution `task_id`.
fn names_task(event: &ExecutionEvent, task_id: Uuid) -> bool {
    let task = task_id.to_string();
    match event {
        ExecutionEvent::AllocationEvent(event) => event.target.value() == task,
        ExecutionEvent::StructureEvent(event) => event
            .item_execution
            .as_ref()
            .is_some_and(|uid| uid.value() == task),
        _ => false,
    }
}

/// A `retry`: the binding's task execution naming `retry_of`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retry {
    /// The terminal task execution done again.
    pub retry_of: HierObjectId,
    /// The coded reason.
    pub reason: Option<DvCodedText>,
}

/// The body of a created record under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: String,
}

/// `POST /task_execution`: `retry` of the terminal task `retry_of` names,
/// at the entity tag `If-Match` names, answered with the new task
/// execution.
///
/// # Errors
///
/// [`proc::IF_MATCH`], [`proc::STALE`], [`proc::NOT_FOUND`],
/// [`proc::STATE`] for a task the draft does not retry, and
/// [`proc::UNAVAILABLE`].
pub async fn retry(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let body: Retry = binding::json(&body)?;
    let (task_id, _, expected, key) = api
        .task_at(&principal, body.retry_of.value(), &headers)
        .await?;
    let (at, who) = (api.now().await?, caller(&principal));
    let new = executor::retry(
        api.store.pool(),
        task_id,
        expected,
        Act {
            caller: &who,
            at: &at,
            reason: body.reason.as_ref(),
        },
        api.task_recording(key.as_ref()),
    )
    .await
    .map_err(|error| match error {
        ExecutorError::Conflict { .. } => stale(),
        error => executor_error(error),
    })?;
    let made = executor::read_task(api.store.pool(), new, key.as_ref())
        .await
        .map_err(executor_error)?;
    Ok(Created {
        location: format!("/task_execution/{new}"),
        tag: Some(Tag::new(new, made.row_version)),
        identifier: Identifier {
            uid: new.to_string(),
        },
        representation: made.task,
    }
    .answer(Prefer::of(&headers)))
}

fn code_refused(error: CodeError) -> ApiError {
    match error {
        CodeError::NotATask => not_found(),
        CodeError::Conflict { .. } => stale(),
        refusal @ CodeError::Terminal(_) => ApiError::new(proc::STATE, refusal.to_string()),
        error => ApiError::store(&error),
    }
}

/// The `200` or `204` answer of a `PUT` or `DELETE` on the task `task_id`.
async fn changed(
    api: &Api,
    task_id: Uuid,
    key: Option<&SubjectKey>,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let after = executor::read_task(api.store.pool(), task_id, key)
        .await
        .map_err(executor_error)?;
    let tag = Tag::new(task_id, after.row_version);
    let prefer = Prefer::of(headers);
    if prefer.answer == Return::Minimal {
        let mut response = StatusCode::NO_CONTENT.into_response();
        if let Some(value) = tag.header() {
            response.headers_mut().insert(http::header::ETAG, value);
        }
        return Ok(response);
    }
    Ok(binding::read(&after.task, Some(&tag)))
}

/// `PUT /task_execution/{uid}/business_status`: `set_business_status`.
///
/// # Errors
///
/// [`proc::IF_MATCH`], [`proc::STALE`], [`proc::NOT_FOUND`],
/// [`proc::STATE`] for a terminal task, [`proc::REQUEST`] for a body that is
/// no `DV_CODED_TEXT`, and [`proc::UNAVAILABLE`].
pub async fn set_business_status(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let (task_id, _, expected, key) = api.task_at(&principal, &text, &headers).await?;
    let code: DvCodedText = binding::json(&body)?;
    let now = zoned(&api.now().await?)?;
    let tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let at = (task_id, expected, key.as_ref());
    set_code(
        &api,
        &principal,
        tx,
        at,
        (Field::BusinessStatus, &code),
        &now,
        &headers,
    )
    .await
}

/// Sets `field` of the task at `at` (its id, the row version read and its
/// subject key) to `code` in `tx` as the caller's own act, commits, and
/// answers with the task as it now stands.
async fn set_code(
    api: &Api,
    principal: &Principal,
    mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    (task_id, expected, key): (Uuid, i64, Option<&SubjectKey>),
    (field, code): (Field, &DvCodedText),
    now: &jiff::ZonedDateTime,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    codes::set_in(
        &mut tx,
        Setting {
            task: task_id,
            expected,
            field,
            code: Some(code),
            source: EventSource::Performer,
            actor: &principal.actor,
            reason: None,
            now,
        },
        api.task_recording(key),
    )
    .await
    .map_err(code_refused)?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    changed(api, task_id, key, headers).await
}

/// `PUT /task_execution/{uid}/priority`: `set_priority`; on a task whose
/// priority an unattended act set, a clinician's reset, which pins the task
/// and is written with its journal entry (section 10.2).
///
/// # Errors
///
/// [`proc::IF_MATCH`], [`proc::STALE`], [`proc::NOT_FOUND`],
/// [`proc::STATE`] for a terminal task, [`proc::PARAMETER`] for a reset to a
/// code outside the `task priority` codes, [`proc::REQUEST`] for a body
/// that is no `DV_CODED_TEXT`, and [`proc::UNAVAILABLE`], among them a
/// journal that refuses the reset.
pub async fn set_priority(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let (task_id, _, expected, key) = api.task_at(&principal, &text, &headers).await?;
    let code: DvCodedText = binding::json(&body)?;
    let now = zoned(&api.now().await?)?;
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let automated = priority::automated(&mut tx, task_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    if !automated {
        let at = (task_id, expected, key.as_ref());
        return set_code(
            &api,
            &principal,
            tx,
            at,
            (Field::Priority, &code),
            &now,
            &headers,
        )
        .await;
    }
    let reset_to = Priority::of(&code).ok_or_else(|| {
        ApiError::new(
            proc::PARAMETER,
            "an unattended act's priority is reset to a task priority code",
        )
    })?;
    let written = priority::reset(
        &mut tx,
        &api.kek,
        api.lane.signer(),
        api.lane.view(),
        &Reset {
            task: task_id,
            priority: Some(reset_to),
            performer: &principal.actor,
            by: principal.person.subject(),
            now: &now,
            data_category: DATA_CATEGORY,
        },
    )
    .await;
    journaled(&api, tx, written.map(|_| ())).await?;
    changed(&api, task_id, key.as_ref(), &headers).await
}

/// `DELETE /task_execution/{uid}/priority`: clears a clinician's pin on the
/// task, written with its journal entry, so an unattended act may set its
/// priority again (section 10.1).
///
/// # Errors
///
/// [`proc::IF_MATCH`], [`proc::STALE`], [`proc::NOT_FOUND`] for no such
/// task, one the caller may not read or one with no pin, and
/// [`proc::UNAVAILABLE`].
pub async fn clear_pin(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (task_id, _, _, _) = api.task_at(&principal, &text, &headers).await?;
    let tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let mut tx = tx;
    let written = priority::clear_pin(
        &mut tx,
        api.lane.signer(),
        api.lane.view(),
        task_id,
        principal.person.subject(),
    )
    .await;
    journaled(&api, tx, written.map(|_| ())).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Commits `tx` once `written` holds and lets the journal lane publish, or
/// judges the refusal once it is rolled back: a restore the append found
/// enters safe mode (section 8.5).
async fn journaled(
    api: &Api,
    tx: sqlx::Transaction<'static, sqlx::Postgres>,
    written: Result<(), PriorityError>,
) -> Result<(), ApiError> {
    match written {
        Ok(()) => {
            tx.commit().await.map_err(|error| ApiError::store(&error))?;
            api.lane.committed();
            Ok(())
        }
        Err(error) => {
            drop(tx);
            Err(match error {
                PriorityError::NotOpen => ApiError::new(proc::STATE, error.to_string()),
                PriorityError::NotPinned | PriorityError::NotAutomated => {
                    ApiError::new(proc::NOT_FOUND, error.to_string())
                }
                PriorityError::Journal(ref journal) if journal.is_restore() => {
                    if let Err(entry) = api.lane.enter_safe_mode().await {
                        return Err(ApiError::store(&entry));
                    }
                    ApiError::store(&JournalError::SafeMode)
                }
                error => ApiError::store(&error),
            })
        }
    }
}
