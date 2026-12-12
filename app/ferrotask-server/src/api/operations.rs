// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The execution operations of the PROC 2.0.0 draft that change a created
//! execution ("Execution operations"; `docs/architecture.md` sections 7.2,
//! 7.5 and 7.8).
//!
//! They are `update_execution`, `suspend_execution`, `resume_execution`,
//! `cancel_execution`, `abandon_execution`, `replace_execution`,
//! `mark_execution_in_error` and `notify`, each one store transaction for a
//! caller who reads the execution's EHR, the caller's act recorded with
//! `source` `performer`. The right to correct records is the
//! `record_corrector` role claim (section 7.7), and a notification's poster
//! holds the `PERFORMER_SPEC` roles its token's role claims map to.

use axum::Json;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ferrotask_engine::arm::events::Poster;
use ferrotask_engine::execution::{Act, Concept, Ending, Loaded, Work};
use ferrotask_engine::history::Attribution;
use ferrotask_engine::lifecycle::Commits;
use ferrotask_engine::perform;
use ferrotask_engine::phase;
use ferrotask_store::executor::{self, Replacing, Updating};
use ferrotask_store::library;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::timing::{self, Notification, task_definitions};
use ferrotask_store::transition::Recording;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::history::event_source::EventSource;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::executions::{Parameter, caller, supplied, work_plan};
use crate::api::problem::{ApiError, Kind};
use crate::api::{Api, BASE, DATA_CATEGORY, Principal, Shared, executor_error, not_found, uid};
use crate::settings::rights::Role;

/// An execution the caller reads, with its definition.
struct Running {
    id: Uuid,
    key: Option<SubjectKey>,
    plan: WorkPlan,
    refined: Vec<TaskDefinition>,
}

impl Running {
    /// The recording of the caller's act on the execution.
    fn recording<'a>(&'a self, api: &'a Api) -> Recording<'a> {
        Recording {
            data_category: DATA_CATEGORY,
            subject: self.key.as_ref(),
            service: Some(api.service.client_id()),
        }
    }

    /// How an operation reads each open task's work: who does it, from its
    /// item's class, and whether it commits to an EHR, from its definition.
    fn classify(&self, task: &TaskExecution) -> (Work, Commits) {
        let item = phase::plan_item(&self.plan, &task.item_id);
        // NOTE: no specification governs this: our own design; an item the definition does not hold is read as a person's task that commits, under which the engine moves it least.
        let Some(item) = item else {
            return (Work::Person, Commits::ToEhr);
        };
        let work = match item {
            PlanItem::SubPlanTask(_) => Work::SubPlan,
            PlanItem::DecisionTask(_) => Work::Decision,
            PlanItem::HandOffTask(_)
            | PlanItem::ExternalRequestTask(_)
            | PlanItem::SystemRequestTask(_) => Work::Dispatch,
            PlanItem::PerformableTask(_) | PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => {
                Work::Person
            }
        };
        let commits = perform::work(item, perform::refined(item, &self.refined))
            .map_or(Commits::ToEhr, |work| work.task.commits);
        (work, commits)
    }
}

impl Api {
    /// The execution `text` names, when the caller reads its EHR, with its
    /// definition and the task definitions its tasks refine.
    async fn running(&self, principal: &Principal, text: &str) -> Result<Running, ApiError> {
        let id = uid(text)?;
        let key = self.execution_key(principal, id).await?;
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let (_, canonical) = library::definition_of(&mut conn, id)
            .await
            .map_err(|error| ApiError::store(&error))?
            .ok_or_else(not_found)?;
        let plan = work_plan(&canonical)?;
        let refined = task_definitions(&mut conn, &plan)
            .await
            .map_err(executor_error)?;
        Ok(Running {
            id,
            key,
            plan,
            refined,
        })
    }
}

/// An operation's optional coded reason.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reasoned {
    /// The coded reason.
    pub reason: Option<DvCodedText>,
}

/// The reason an optional body carries.
fn reason(body: Option<Json<Reasoned>>) -> Option<DvCodedText> {
    body.and_then(|Json(body)| body.reason)
}

/// An `update_execution` of a `planned` execution.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    /// The parameter values it sets.
    #[serde(default)]
    pub parameters: Vec<Parameter>,
    /// The new `based_on`.
    pub based_on: Option<Vec<LocatableRef>>,
    /// The new `encounter`.
    pub encounter: Option<ObjectRef>,
    /// The new `timeline_origin`.
    pub timeline_origin: Option<Iso8601DateTime>,
}

/// `update_execution`: replaces each field given of a `planned` execution.
///
/// # Errors
///
/// [`Kind::NotFound`] for no such execution or one the caller may not
/// read, [`Kind::Refused`] for one that is not `planned`,
/// [`Kind::Unprocessable`] for a parameter the definition does not hold or
/// an ill-typed one, or an update that changes nothing, and
/// [`Kind::StoreUnavailable`].
pub async fn update(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    Json(body): Json<Update>,
) -> Result<Response, ApiError> {
    let running = api.running(&principal, &text).await?;
    let parameters = supplied(body.parameters)?;
    let (at, who) = (api.now().await?, caller(&principal));
    executor::update(
        api.store.pool(),
        Updating {
            execution: running.id,
            definition: &running.plan,
            parameters: &parameters,
            based_on: body.based_on,
            encounter: body.encounter,
            timeline_origin: body.timeline_origin,
            act: Act {
                caller: &who,
                at: &at,
                reason: None,
            },
        },
        running.recording(&api),
    )
    .await
    .map_err(executor_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `suspend_execution`: suspends an `active` execution and each underway
/// task of a person in it.
///
/// # Errors
///
/// [`Kind::NotFound`] for no such execution or one the caller may not
/// read, [`Kind::Refused`] for one that is not `active`, [`Kind::Stale`]
/// for a concurrent change, and [`Kind::StoreUnavailable`].
pub async fn suspend(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    body: Option<Json<Reasoned>>,
) -> Result<Response, ApiError> {
    let running = api.running(&principal, &text).await?;
    let (at, who, reason) = (api.now().await?, caller(&principal), reason(body));
    ferrotask_store::control::suspend(
        api.store.pool(),
        api.service.cdr(),
        running.id,
        &|task| running.classify(task),
        Act {
            caller: &who,
            at: &at,
            reason: reason.as_ref(),
        },
        running.recording(&api),
    )
    .await
    .map_err(executor_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `resume_execution`: resumes a `suspended` execution and the tasks its
/// suspension suspended.
///
/// # Errors
///
/// [`Kind::NotFound`] for no such execution or one the caller may not
/// read, [`Kind::Refused`] for one that is not `suspended`,
/// [`Kind::Stale`] for a concurrent change, [`Kind::CdrFailed`] and
/// [`Kind::StoreUnavailable`].
pub async fn resume(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    body: Option<Json<Reasoned>>,
) -> Result<Response, ApiError> {
    let running = api.running(&principal, &text).await?;
    let (at, who, reason) = (api.now().await?, caller(&principal), reason(body));
    ferrotask_store::control::resume(
        api.store.pool(),
        api.service.cdr(),
        running.id,
        &|task| running.classify(task),
        Act {
            caller: &who,
            at: &at,
            reason: reason.as_ref(),
        },
        running.recording(&api),
    )
    .await
    .map_err(executor_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Ends the execution `text` names by `ending`.
async fn end(
    api: &Api,
    principal: &Principal,
    text: &str,
    ending: Ending,
    reason: Option<DvCodedText>,
) -> Result<Response, ApiError> {
    let running = api.running(principal, text).await?;
    let (at, who) = (api.now().await?, caller(principal));
    executor::end(
        api.store.pool(),
        running.id,
        &ending,
        &|task| running.classify(task),
        Act {
            caller: &who,
            at: &at,
            reason: reason.as_ref(),
        },
        running.recording(api),
    )
    .await
    .map_err(executor_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `cancel_execution`: ends a running execution as `cancelled`.
///
/// # Errors
///
/// [`Kind::NotFound`] for no such execution or one the caller may not
/// read, [`Kind::Refused`] for one that has ended, [`Kind::Stale`] for a
/// concurrent change, and [`Kind::StoreUnavailable`].
pub async fn cancel(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    body: Option<Json<Reasoned>>,
) -> Result<Response, ApiError> {
    end(&api, &principal, &text, Ending::Cancel, reason(body)).await
}

/// `abandon_execution`: ends a running execution as `abandoned`.
///
/// # Errors
///
/// As [`cancel`].
pub async fn abandon(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    body: Option<Json<Reasoned>>,
) -> Result<Response, ApiError> {
    end(&api, &principal, &text, Ending::Abandon, reason(body)).await
}

/// A `replace_execution` by a newer version of the definition.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replace {
    /// The content hash of the newer definition version, in hexadecimal.
    pub definition: String,
    /// The coded reason.
    pub reason: Option<DvCodedText>,
}

/// The execution a replacement created.
#[derive(Debug, Serialize)]
struct Replaced {
    uid: String,
}

/// Whether two definition identifiers name the same namespace, class and
/// concept.
fn concept(old: &str, new: &str) -> Result<Concept, ApiError> {
    let read = |value: &str| {
        ferrotask_tp::id::definition_id(value).map_err(|_unread| {
            ApiError::new(Kind::Unprocessable, "a definition identifier does not read")
        })
    };
    let (old, new) = (read(old)?, read(new)?);
    Ok(
        if old.namespace == new.namespace && old.class == new.class && old.concept == new.concept {
            Concept::Same
        } else {
            Concept::Other
        },
    )
}

/// `replace_execution`: abandons a running execution and creates one for a
/// newer version of its definition, answering the new execution's uid.
///
/// # Errors
///
/// [`Kind::InvalidRequest`] for a hash that is no SHA-256,
/// [`Kind::NotFound`] for no such execution, one the caller may not read
/// or no such definition, [`Kind::Refused`] for an execution that has
/// ended, [`Kind::Unprocessable`] for a definition that is no newer
/// version of the same concept or not usable, [`Kind::Stale`] for a
/// concurrent change, and [`Kind::StoreUnavailable`].
pub async fn replace(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    Json(body): Json<Replace>,
) -> Result<Response, ApiError> {
    let running = api.running(&principal, &text).await?;
    let hash = hex::decode(&body.definition)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| {
            ApiError::new(
                Kind::InvalidRequest,
                "the definition is no SHA-256 in hexadecimal",
            )
        })?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::read(&mut conn, &hash)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(Kind::NotFound, "no definition is stored under the hash"))?;
    drop(conn);
    let newer = work_plan(&stored.canonical)?;
    // NOTE: PROC 2.0.0 draft, "Execution operations": a definition is usable in published or release_candidate.
    let loaded = match newer
        .description
        .as_deref()
        .map(|description| description.lifecycle_state.as_str())
    {
        Some("published" | "release_candidate") => Loaded::Usable,
        _ => Loaded::NotUsable,
    };
    let concept = concept(
        &running.plan.definition_id.value,
        &newer.definition_id.value,
    )?;
    let (at, who) = (api.now().await?, caller(&principal));
    let new = executor::replace(
        api.store.pool(),
        Replacing {
            execution: running.id,
            definition: &newer.definition_id,
            artefact: &hash,
            loaded,
            concept,
            manifest: None,
            modules: None,
            act: Act {
                caller: &who,
                at: &at,
                reason: body.reason.as_ref(),
            },
        },
        &|task| running.classify(task),
        running.recording(&api),
    )
    .await
    .map_err(executor_error)?;
    let mut response = (
        StatusCode::CREATED,
        Json(Replaced {
            uid: new.to_string(),
        }),
    )
        .into_response();
    if let Ok(location) = http::HeaderValue::from_str(&format!("{BASE}/executions/{new}")) {
        response
            .headers_mut()
            .insert(http::header::LOCATION, location);
    }
    Ok(response)
}

/// `mark_execution_in_error`: moves the execution and every open record in
/// it to `entered_in_error`, for a caller with the right to correct
/// records.
///
/// # Errors
///
/// [`Kind::NotFound`] for no such execution or one the caller may not
/// read, [`Kind::NotEntitled`] for a caller without the right to correct
/// records, [`Kind::Refused`] for one already entered in error,
/// [`Kind::Stale`] for a concurrent change, and
/// [`Kind::StoreUnavailable`].
pub async fn mark_in_error(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    body: Option<Json<Reasoned>>,
) -> Result<Response, ApiError> {
    let running = api.running(&principal, &text).await?;
    let (at, who, reason) = (api.now().await?, caller(&principal), reason(body));
    ferrotask_store::control::mark_in_error(
        api.store.pool(),
        running.id,
        &|task| running.classify(task),
        principal.person.holds(Role::RecordCorrector),
        Act {
            caller: &who,
            at: &at,
            reason: reason.as_ref(),
        },
        running.recording(&api),
    )
    .await
    .map_err(executor_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// A `notify` of an execution.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notify {
    /// The notification kind.
    pub kind: DvCodedText,
    /// The coded reason.
    pub reason: Option<DvCodedText>,
}

/// `notify`: records the notification and lets every armed
/// `NOTIFICATION_EVENT` of its kind whose `from` admits the caller occur.
///
/// # Errors
///
/// [`Kind::NotFound`] for no such execution or one the caller may not
/// read, [`Kind::NotEntitled`] when an item waits for the kind and no
/// event of it admits the caller, [`Kind::CdrFailed`] and
/// [`Kind::StoreUnavailable`].
pub async fn notify(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    Json(body): Json<Notify>,
) -> Result<Response, ApiError> {
    let running = api.running(&principal, &text).await?;
    let attribution = Attribution::new(EventSource::Notification, Some(principal.actor.clone()))
        .map_err(|error| ApiError::store(&error))?;
    let at = api.now().await?;
    let now = at
        .value
        .parse::<jiff::Timestamp>()
        .map_err(|error| ApiError::store(&error))?
        .to_zoned_datetime(jiff::tz::TimeZone::UTC);
    timing::notify(
        api.store.pool(),
        api.service.cdr(),
        running.id,
        Notification {
            kind: &body.kind,
            poster: Poster {
                roles: &principal.roles,
                function: None,
                location: None,
                organisation: None,
                party: None,
            },
            attribution: &attribution,
            reason: body.reason.as_ref(),
        },
        &now,
        running.recording(&api),
    )
    .await
    .map_err(executor_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
