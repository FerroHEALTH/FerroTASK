// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The task execution routes: a task's read and its `transition`.
//!
//! A task execution is read at `GET /task_execution/{uid}`, and under
//! `/ehr/{ehr_id}/` for its patient; the PROC 2.0.0 draft's task operation
//! `transition` is a `POST` of `UPDATE_TASK_TRANSITION` to
//! `/task_execution/{uid}/transition`, through [`crate::task::transition`]
//! (`docs/architecture.md` sections 7.3, 8.2, 9.4 and 11.1).
//!
//! The read answers the task's entity tag, and a `transition` names it in
//! `If-Match`: a stale one answers `412` and a missing one `400`, so two
//! performers never both move one task. A performer's FLAT document, whose
//! template `openehr-template-id` names, is committed to the task's
//! patient's EHR through the CDR acting for the performer, built through
//! the task's template, before the move is recorded.

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::HeaderMap;
use axum::response::Response;
use ferrotask_cdr::commit::compose::{CommitTemplate, FlatDocument};
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_engine::execution::{Act, Caller, Source};
use ferrotask_engine::perform::{self, Rights};
use ferrotask_store::execution;
use ferrotask_store::executor::{self, TaskRead};
use ferrotask_store::library;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::timing::task_definitions;
use ferrotask_store::transition::{Applied, Recording};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::binding::{self, Created, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::external;
use crate::api::{Api, DATA_CATEGORY, Principal, Shared, executor_error, not_found, uid};
use crate::settings::rights::Role;
use crate::task::{self, PerformerCommit, Request, TaskError};

/// A `transition` of one task execution, the binding's
/// `UPDATE_TASK_TRANSITION` with its composition in FLAT.
// TODO(#873): read the generated `UPDATE_TASK_TRANSITION` once its composition takes a Simplified Format.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateTaskTransition {
    /// The verb.
    pub transition: TaskTransition,
    /// The coded reason.
    pub reason: Option<DvCodedText>,
    /// The comment.
    pub comment: Option<String>,
    /// Entries the performer committed beforehand.
    #[serde(default)]
    pub entries: Vec<LocatableRef>,
    /// A FLAT document the move commits for the performer, built through
    /// the task's template, which `openehr-template-id` names.
    pub composition: Option<FlatDocument>,
}

/// The body of a created event under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
pub(crate) struct EventIdentifier {
    pub(crate) work_plan_execution: String,
    pub(crate) sequence: i64,
}

impl Api {
    /// The task execution `task` with the key it opens under, when
    /// `principal` reads the EHR it is sealed under.
    pub(crate) async fn task(
        &self,
        principal: &Principal,
        task: Uuid,
    ) -> Result<(TaskRead, Option<SubjectKey>), ApiError> {
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let item_key = execution::item_key(&mut conn, task)
            .await
            .map_err(|error| match error {
                execution::ExecutionError::Unknown => not_found(),
                error => ApiError::store(&error),
            })?;
        drop(conn);
        let key = match item_key {
            Some(key_id) => Some(self.readable_key(principal, key_id).await?),
            None => None,
        };
        let read = executor::read_task(self.store.pool(), task, key.as_ref())
            .await
            .map_err(executor_error)?;
        Ok((read, key))
    }
}

/// Whether `principal`'s grant covers the route on the task `read`, by its
/// work plan's definition and its EHR.
pub(crate) fn authorised(principal: &Principal, read: &TaskRead) -> Result<(), ApiError> {
    let ehr = read
        .task
        .ehr_id
        .as_ref()
        .or(read.work_plan.ehr_id.as_ref())
        .map(HierObjectId::value);
    principal.authorise(&read.work_plan.definition.value, ehr)
}

/// The answer of a task read: the task execution with its entity tag,
/// `404` when `ehr` names another EHR than the task's.
async fn read(
    api: &Api,
    principal: &Principal,
    text: &str,
    ehr: Option<&str>,
) -> Result<Response, ApiError> {
    let task_id = uid(text)?;
    let (read, _key) = api.task(principal, task_id).await?;
    authorised(principal, &read)?;
    if let Some(ehr) = ehr {
        let own = read
            .task
            .ehr_id
            .as_ref()
            .or(read.work_plan.ehr_id.as_ref())
            .map(HierObjectId::value);
        if own != Some(ehr) {
            return Err(not_found());
        }
    }
    let tag = Tag::new(task_id, read.row_version);
    Ok(binding::read(&read.task, Some(&tag)))
}

/// A task execution with its entity tag.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such task or one the caller may not read,
/// [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    read(&api, &principal, &text, None).await
}

/// A task execution under the EHR the path names.
///
/// # Errors
///
/// As [`get`], and [`proc::NOT_FOUND`] for a task of another EHR.
pub async fn get_in_ehr(
    api: Shared,
    principal: Principal,
    Path((ehr_id, text)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    read(&api, &principal, &text, Some(&ehr_id)).await
}

/// The refusal that answers a `transition` that was not made.
fn refused(error: TaskError) -> ApiError {
    match error {
        TaskError::Conflict { .. } => {
            ApiError::new(proc::STALE, "the task changed since it was read")
        }
        TaskError::Executor(error) => executor_error(error),
        TaskError::Cdr(error) => ApiError::cdr(&error),
        refusal @ (TaskError::NotInDefinition
        | TaskError::NoCommit
        | TaskError::Template
        | TaskError::Patient(_)
        | TaskError::Compose(_)) => ApiError::new(proc::COMMIT, refusal.to_string()),
        TaskError::Attempt(error) => ApiError::new(proc::CDR, error.to_string()),
        error => ApiError::store(&error),
    }
}

/// The template a performer's composition for the task `item_id` is built
/// through, fetched from the CDR acting for `principal`.
async fn commit_template(
    principal: &Principal,
    plan: &WorkPlan,
    refined: &[TaskDefinition],
    item_id: &str,
    named: &str,
) -> Result<CommitTemplate, ApiError> {
    let work = perform::work_of(plan, refined, item_id).ok_or_else(not_found)?;
    let template_id = work.template.ok_or_else(|| {
        ApiError::new(proc::COMMIT, "a task with no template takes no composition")
    })?;
    if named != template_id.value {
        return Err(ApiError::new(
            proc::COMMIT,
            "openehr-template-id is not the task's template",
        ));
    }
    let fetched = principal
        .cdr
        .template(&TemplateId::Adl14(template_id.value.clone()))
        .await
        .map_err(|error| ApiError::cdr(&error))?;
    let Template::Adl14(xml) = fetched else {
        return Err(ApiError::new(
            proc::COMMIT,
            "the task's template is no ADL 1.4 OPT",
        ));
    };
    CommitTemplate::from_opt14(&xml).map_err(|error| ApiError::new(proc::COMMIT, error.to_string()))
}

/// The template `openehr-template-id` names, which a FLAT document needs
/// (ITS-REST Overview, "openehr-template-id").
fn template_named(headers: &HeaderMap) -> Result<String, ApiError> {
    headers
        .get("openehr-template-id")
        .ok_or_else(|| {
            ApiError::new(
                proc::REQUEST,
                "a FLAT composition names its template in openehr-template-id",
            )
        })?
        .to_str()
        .map(str::to_owned)
        .map_err(|_not_text| ApiError::new(proc::REQUEST, "openehr-template-id is no text"))
}

/// `transition`: the verb applied to the task at the entity tag
/// `If-Match` names, committing the performer's FLAT document first when
/// the body carries one; `201` with the `Location` of its
/// `TASK_TRANSITION_EVENT`.
///
/// # Errors
///
/// [`proc::IF_MATCH`] without `If-Match`, [`proc::STALE`] for a stale one,
/// [`proc::REQUEST`] for a body or header that does not read or an
/// `openehr-version` or committer the binding does not take,
/// [`proc::NOT_FOUND`] for no such task or one the caller may not read,
/// [`proc::STATE`] for a move the transition table refuses,
/// [`proc::COMMIT`] for a composition or entries the task does not take,
/// [`proc::CDR`] and [`proc::UNAVAILABLE`]. A performer's start of an
/// external request posts it first ([`external::ExternalRequests::start`]).
pub async fn transition(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let task_id = uid(&text)?;
    binding::no_committer(&headers)?;
    if headers.contains_key("openehr-version") {
        return Err(ApiError::new(
            proc::REQUEST,
            "a performer's commit makes a new composition, which takes no openehr-version",
        ));
    }
    let (read, key) = api.task(&principal, task_id).await?;
    authorised(&principal, &read)?;
    Tag::new(task_id, read.row_version).check(&headers)?;
    let expected = read.row_version;
    let body: UpdateTaskTransition = binding::json(&body)?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let (_, plan) = library::work_plan_of(&mut conn, read.execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(not_found)?;
    let refined = task_definitions(&mut conn, &[&*plan])
        .await
        .map_err(executor_error)?;
    drop(conn);
    let template = match &body.composition {
        Some(_) => {
            let named = template_named(&headers)?;
            Some(commit_template(&principal, &plan, &refined, &read.task.item_id, &named).await?)
        }
        None => None,
    };
    let at = api.now().await?;
    let who = Caller {
        source: Source::Performer,
        actor: principal.actor.clone(),
    };
    if external::starts(&plan, &read.task.item_id, &body.transition) {
        if body.composition.is_some() || !body.entries.is_empty() {
            return Err(ApiError::new(
                proc::REQUEST,
                "an external request's start carries no record",
            ));
        }
        let applied = start_external(&api, (task_id, expected), &who, &at, key.as_ref()).await?;
        return task_event(&api, task_id, applied.event, key.as_ref(), &headers).await;
    }
    let commit = match (&template, &body.composition) {
        (Some(template), Some(flat)) => Some(PerformerCommit {
            template,
            flat,
            committer: &principal.actor,
            description: None,
        }),
        _ => None,
    };
    let applied = task::transition(
        &api.store,
        &principal.cdr,
        api.service.cdr(),
        Request {
            task: task_id,
            expected,
            verb: &body.transition,
            definition: &plan,
            task_definitions: &refined,
            commit,
            entries: body.entries,
            rights: Rights {
                reassign: principal.person.holds(Role::Assigner),
                correct_records: principal.person.holds(Role::RecordCorrector),
            },
            comment: body.comment,
            act: Act {
                caller: &who,
                at: &at,
                reason: body.reason.as_ref(),
            },
        },
        Recording {
            data_category: DATA_CATEGORY,
            subject: key.as_ref(),
            service: Some(api.service.client_id()),
            keyring: Some(&api.keyring),
        },
    )
    .await
    .map_err(refused)?;
    task_event(&api, task_id, applied.event, key.as_ref(), &headers).await
}

/// A performer's start of an external request, dispatched inside their
/// request ([`external::ExternalRequests::start`]).
async fn start_external(
    api: &Api,
    (task, expected): (Uuid, i64),
    by: &Caller,
    at: &Iso8601DateTime,
    key: Option<&SubjectKey>,
) -> Result<Applied, ApiError> {
    let external = api.external.as_deref().ok_or_else(|| {
        ApiError::new(
            proc::UNAVAILABLE,
            "no external system is configured to dispatch to",
        )
    })?;
    let now = at
        .value
        .parse::<jiff::Timestamp>()
        .map_err(|_not_instant| {
            ApiError::new(proc::FAILED, "the database clock read as no instant")
        })?
        .to_zoned_datetime(jiff::tz::TimeZone::UTC);
    external
        .start(
            (&api.store, api.service.cdr()),
            &external::Starting {
                task,
                expected,
                by,
                now: &now,
            },
            Recording {
                data_category: DATA_CATEGORY,
                subject: key,
                service: Some(api.service.client_id()),
                keyring: Some(&api.keyring),
            },
        )
        .await
        .map_err(|error| external::refused(&error))
}

/// The `201` answer of the event at `sequence` of the execution's history,
/// with `Location`, the record's `tag` and its `representation`.
pub(crate) fn event_created<R: Serialize>(
    (execution_id, sequence): (Uuid, i64),
    tag: Tag,
    representation: R,
    headers: &HeaderMap,
) -> Response {
    Created {
        location: format!("/work_plan_execution/{execution_id}/history/{sequence}"),
        tag: Some(tag),
        identifier: EventIdentifier {
            work_plan_execution: execution_id.to_string(),
            sequence,
        },
        representation,
    }
    .answer(Prefer::of(headers))
}

/// The answer of an operation on `task_id` whose event is at `sequence`:
/// `201` with the event's `Location` and the task's new entity tag.
pub(crate) async fn task_event(
    api: &Api,
    task_id: Uuid,
    sequence: i64,
    key: Option<&SubjectKey>,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let after = executor::read_task(api.store.pool(), task_id, key)
        .await
        .map_err(executor_error)?;
    Ok(event_created(
        (after.execution_id, sequence),
        Tag::new(task_id, after.row_version),
        after.task,
        headers,
    ))
}
