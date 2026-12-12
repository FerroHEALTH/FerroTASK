// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `tasks` routes: a task execution's read and the PROC 2.0.0 draft's
//! task operation `transition` ("Task operations"), through
//! [`crate::task::transition`] (`docs/architecture.md` sections 7.3, 8.2 and
//! 9.4).
//!
//! The read answers the task's row version as its `ETag`, and a
//! `transition` names it in `If-Match`: a stale one answers `412` and a
//! missing one `428`, so two performers never both move one task. A
//! performer's FLAT document is committed to the task's patient's EHR
//! through the CDR acting for the performer, built through the task's
//! template, before the move is recorded.

use axum::Json;
use axum::extract::Path;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use ferrotask_cdr::commit::compose::{CommitTemplate, FlatDocument};
use ferrotask_engine::cdr::{CdrPort, Template, TemplateId};
use ferrotask_engine::execution::{Act, Caller, Source};
use ferrotask_engine::perform::{self, Rights};
use ferrotask_store::execution;
use ferrotask_store::executor::{self, TaskRead};
use ferrotask_store::library;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::timing::task_definitions;
use ferrotask_store::transition::Recording;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_transition::TaskTransition;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::problem::{ApiError, Kind};
use crate::api::{Api, DATA_CATEGORY, Principal, Shared, executor_error, not_found, uid};
use crate::task::{self, PerformerCommit, Request, TaskError};

/// A `transition` of one task execution.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    /// The verb.
    pub verb: TaskTransition,
    /// The coded reason.
    pub reason: Option<DvCodedText>,
    /// The comment.
    pub comment: Option<String>,
    /// Entries the performer committed beforehand.
    #[serde(default)]
    pub entries: Vec<LocatableRef>,
    /// A FLAT document the move commits for the performer, built through
    /// the task's template.
    pub composition: Option<FlatDocument>,
}

/// The answer of a task read and a `transition`.
#[derive(Debug, Serialize)]
struct Task {
    work_plan_execution: String,
    row_version: i64,
    record: TaskExecution,
}

/// The `ETag` of a row version.
fn etag(row_version: i64) -> Option<HeaderValue> {
    HeaderValue::from_str(&format!("\"{row_version}\"")).ok()
}

/// The answer for a task at `row_version`, with its `ETag`.
fn answer(status: StatusCode, task: Task) -> Response {
    let tag = etag(task.row_version);
    let mut response = (status, Json(task)).into_response();
    if let Some(tag) = tag {
        response.headers_mut().insert(header::ETAG, tag);
    }
    response
}

/// The row version `If-Match` names.
fn if_match(headers: &HeaderMap) -> Result<i64, ApiError> {
    let value = headers.get(header::IF_MATCH).ok_or_else(|| {
        ApiError::new(
            Kind::PreconditionRequired,
            "a transition names the task's row version in If-Match",
        )
    })?;
    value
        .to_str()
        .ok()
        .and_then(|text| text.strip_prefix('"'))
        .and_then(|text| text.strip_suffix('"'))
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| {
            ApiError::new(
                Kind::InvalidRequest,
                "If-Match is not one ETag the task read answered",
            )
        })
}

impl Api {
    /// The task execution `task` with the key it opens under, when
    /// `principal` reads the EHR it is sealed under.
    async fn task(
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

/// A task execution with its row version as its `ETag`.
///
/// # Errors
///
/// [`Kind::NotFound`] for no such task or one the caller may not read,
/// [`Kind::CdrFailed`] and [`Kind::StoreUnavailable`].
pub async fn get(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let (read, _key) = api.task(&principal, uid(&text)?).await?;
    Ok(answer(
        StatusCode::OK,
        Task {
            work_plan_execution: read.execution_id.to_string(),
            row_version: read.row_version,
            record: read.task,
        },
    ))
}

/// The refusal that answers a `transition` that was not made.
fn refused(error: TaskError) -> ApiError {
    match error {
        TaskError::Conflict { .. } => {
            ApiError::new(Kind::Stale, "the task changed since it was read")
        }
        TaskError::Executor(error) => executor_error(error),
        TaskError::Cdr(error) => ApiError::cdr(&error),
        refusal @ (TaskError::NotInDefinition
        | TaskError::NoCommit
        | TaskError::Template
        | TaskError::Patient(_)
        | TaskError::Compose(_)) => ApiError::new(Kind::Unprocessable, refusal.to_string()),
        TaskError::Attempt(error) => ApiError::new(Kind::CdrFailed, error.to_string()),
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
) -> Result<CommitTemplate, ApiError> {
    let work = perform::work_of(plan, refined, item_id).ok_or_else(not_found)?;
    let template_id = work.template.ok_or_else(|| {
        ApiError::new(
            Kind::Unprocessable,
            "a task with no template takes no composition",
        )
    })?;
    let fetched = principal
        .cdr
        .template(&TemplateId::Adl14(template_id.value.clone()))
        .await
        .map_err(|error| ApiError::cdr(&error))?;
    let Template::Adl14(xml) = fetched else {
        return Err(ApiError::new(
            Kind::Unprocessable,
            "the task's template is no ADL 1.4 OPT",
        ));
    };
    CommitTemplate::from_opt14(&xml)
        .map_err(|error| ApiError::new(Kind::Unprocessable, error.to_string()))
}

/// `transition`: the verb applied to the task at the row version
/// `If-Match` names, committing the performer's FLAT document first when
/// the body carries one.
///
/// # Errors
///
/// [`Kind::PreconditionRequired`] without `If-Match`, [`Kind::Stale`] for
/// a stale one, [`Kind::NotFound`] for no such task or one the caller may
/// not read, [`Kind::Refused`] for a move the transition table refuses,
/// [`Kind::Unprocessable`] for a composition or entries the task does not
/// take, [`Kind::CdrFailed`] and [`Kind::StoreUnavailable`].
pub async fn transition(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Transition>,
) -> Result<Response, ApiError> {
    let expected = if_match(&headers)?;
    let task_id = uid(&text)?;
    let (read, key) = api.task(&principal, task_id).await?;
    if read.row_version != expected {
        return Err(ApiError::new(
            Kind::Stale,
            "the task changed since it was read",
        ));
    }
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let (_, canonical) = library::definition_of(&mut conn, read.execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(not_found)?;
    let plan: WorkPlan =
        serde_json::from_slice(&canonical).map_err(|error| ApiError::store(&error))?;
    let refined = task_definitions(&mut conn, &plan)
        .await
        .map_err(executor_error)?;
    drop(conn);
    let template = match &body.composition {
        Some(_) => Some(commit_template(&principal, &plan, &refined, &read.task.item_id).await?),
        None => None,
    };
    let at = api.now().await?;
    let who = Caller {
        source: Source::Performer,
        actor: principal.actor.clone(),
    };
    let commit = match (&template, &body.composition) {
        (Some(template), Some(flat)) => Some(PerformerCommit {
            template,
            flat,
            committer: &principal.actor,
            description: None,
        }),
        _ => None,
    };
    task::transition(
        &api.store,
        &principal.cdr,
        api.service.cdr().cdr(),
        Request {
            task: task_id,
            expected,
            verb: &body.verb,
            definition: &plan,
            task_definitions: &refined,
            commit,
            entries: body.entries,
            rights: Rights::default(),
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
        },
    )
    .await
    .map_err(refused)?;
    let after = executor::read_task(api.store.pool(), task_id, key.as_ref())
        .await
        .map_err(executor_error)?;
    Ok(answer(
        StatusCode::OK,
        Task {
            work_plan_execution: after.execution_id.to_string(),
            row_version: after.row_version,
            record: after.task,
        },
    ))
}
