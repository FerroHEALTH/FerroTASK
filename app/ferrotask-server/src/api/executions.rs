// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The `executions` routes, through the store's executor.
//!
//! They are the PROC 2.0.0 draft's `create_execution`, `activate`,
//! `get_execution` and `read_history` ("Execution operations";
//! `docs/architecture.md` sections 7.2 and 8.4).
//!
//! An individual subject's EHR is resolved through the CDR acting for the
//! caller, and the execution is sealed under that EHR's subject key. A
//! read opens each sealed record only under the key of an EHR the caller
//! reads: an execution whose own record the caller may not read answers
//! `404`, and an item or event of another patient the caller may not read
//! is absent from the answer.

use axum::Json;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ferrotask_engine::execution::{Act, Caller, Loaded, Source};
use ferrotask_engine::focus::{self, Resolution};
use ferrotask_engine::phase::{Create as Creating, Supplied};
use ferrotask_store::execution::{self, Stored};
use ferrotask_store::executor;
use ferrotask_store::history;
use ferrotask_store::library;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::problem::{ApiError, Kind};
use crate::api::{Api, DATA_CATEGORY, Principal, Shared, executor_error, not_found, uid};

/// One parameter value of a `create_execution`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    /// The parameter's `name`.
    pub name: String,
    /// Its type, as `CONTEXT_VARIABLE.type` spells it.
    #[serde(rename = "type")]
    pub r#type: String,
    /// The value, as JSON.
    pub value: Box<serde_json::value::RawValue>,
}

/// A `create_execution` for one or more subjects.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    /// The content hash of the work plan definition, in hexadecimal.
    pub definition: String,
    /// The subjects, each an identifier only, one execution each.
    pub subjects: Vec<PartyProxy>,
    /// The IANA time zone; absent, the deployment's default.
    pub time_zone: Option<String>,
    /// The parameter values.
    #[serde(default)]
    pub parameters: Vec<Parameter>,
    /// The encounter.
    pub encounter: Option<ObjectRef>,
    /// The authorising entries.
    pub based_on: Option<Vec<LocatableRef>>,
}

/// The executions `create_execution` made, one per subject in the order
/// given.
#[derive(Debug, Serialize)]
struct Created {
    executions: Vec<String>,
}

/// The caller as the events of their act name them.
pub(crate) fn caller(principal: &Principal) -> Caller {
    Caller {
        source: Source::Performer,
        actor: principal.actor.clone(),
    }
}

/// The work plan `stored` holds, or the refusal of an artefact that is no
/// work plan.
pub(crate) fn work_plan(canonical: &[u8]) -> Result<WorkPlan, ApiError> {
    serde_json::from_slice(canonical)
        .map_err(|_not_a_plan| ApiError::new(Kind::Unprocessable, "the definition is no WORK_PLAN"))
}

impl Api {
    /// The subject key the work plan execution `execution_id` is sealed
    /// under, when `principal` reads its EHR; `None` for one in the clear.
    pub(crate) async fn execution_key(
        &self,
        principal: &Principal,
        execution_id: Uuid,
    ) -> Result<Option<SubjectKey>, ApiError> {
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let (own, _items) = execution::sealing_keys(&mut conn, execution_id)
            .await
            .map_err(|error| match error {
                execution::ExecutionError::Unknown => not_found(),
                error => ApiError::store(&error),
            })?;
        drop(conn);
        match own {
            Some(key_id) => Ok(Some(self.readable_key(principal, key_id).await?)),
            None => Ok(None),
        }
    }
}

/// The time zone `given`, else the deployment's default, checked as an
/// IANA time zone name.
fn time_zone(api: &Api, given: Option<String>) -> Result<String, ApiError> {
    let zone = match given {
        Some(zone) => zone,
        None => api
            .cache
            .current()
            .map_err(|error| ApiError::store(&error))?
            .groups()
            .locale
            .time_zone
            .clone()
            .ok_or_else(|| {
                ApiError::new(
                    Kind::Unprocessable,
                    "no time zone is given and the deployment names no default",
                )
            })?,
    };
    if jiff::tz::TimeZone::get(&zone).is_err() {
        return Err(ApiError::new(
            Kind::Unprocessable,
            "the time zone is no IANA time zone name",
        ));
    }
    Ok(zone)
}

/// The parameter values as `create_execution` takes them.
#[expect(
    clippy::disallowed_types,
    reason = "the parameter's value, the JSON value the generated CONTEXT_VALUE.value holds"
)]
pub(crate) fn supplied(parameters: Vec<Parameter>) -> Result<Vec<Supplied>, ApiError> {
    parameters
        .into_iter()
        .map(|parameter| {
            let value: serde_json::Value =
                serde_json::from_str(parameter.value.get()).map_err(|_unread| {
                    ApiError::new(Kind::InvalidRequest, "a parameter value is no JSON")
                })?;
            Ok(Supplied {
                name: parameter.name,
                r#type: parameter.r#type,
                value,
            })
        })
        .collect()
}

/// The EHR of an individual `subject`, resolved through the CDR acting for
/// `principal`, with its subject key; neither for a group subject.
async fn resolve(
    api: &Api,
    principal: &Principal,
    subject_kind: &SubjectKind,
    subject: &PartyProxy,
) -> Result<(Option<HierObjectId>, Option<SubjectKey>), ApiError> {
    Ok(match subject_kind {
        SubjectKind::Individual => {
            let PartyProxy::PartySelf(party) = subject else {
                return Err(ApiError::new(
                    Kind::Unprocessable,
                    "an individual subject is a PARTY_SELF naming the person",
                ));
            };
            let reference = party.external_ref.as_deref().cloned().ok_or_else(|| {
                ApiError::new(
                    Kind::Unprocessable,
                    "an individual subject names the person by external_ref",
                )
            })?;
            let resolution = focus::resolve(&principal.cdr, Some(ObjectRef::PartyRef(reference)))
                .await
                .map_err(|error| match error {
                    focus::ReachedError::Cdr(error) => ApiError::cdr(&error),
                    error => ApiError::new(Kind::Unprocessable, error.to_string()),
                })?;
            let Resolution::Patient { ehr, .. } = resolution else {
                return Err(ApiError::new(
                    Kind::Unprocessable,
                    "the individual subject's EHR cannot be resolved",
                ));
            };
            let key = subject::key_for(api.store.pool(), ehr.value(), &api.lookup, &api.kek)
                .await
                .map_err(|error| ApiError::store(&error))?;
            (Some(ehr), Some(key))
        }
        _ => (None, None),
    })
}

/// `create_execution` for each subject the body names, all or none (PROC
/// 2.0.0 draft, "Execution operations").
///
/// # Errors
///
/// [`Kind::InvalidRequest`] for a hash that is no SHA-256 or no subject,
/// [`Kind::NotFound`] for no such definition, [`Kind::Unprocessable`] for
/// a request the draft refuses (a subject whose EHR does not resolve, a
/// time zone that is no IANA zone name, a parameter missing or ill-typed),
/// [`Kind::CdrFailed`] and [`Kind::StoreUnavailable`].
pub async fn create(
    api: Shared,
    principal: Principal,
    Json(body): Json<Create>,
) -> Result<Response, ApiError> {
    let hash = hex::decode(&body.definition)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| {
            ApiError::new(
                Kind::InvalidRequest,
                "the definition is no SHA-256 in hexadecimal",
            )
        })?;
    if body.subjects.is_empty() {
        return Err(ApiError::new(
            Kind::InvalidRequest,
            "create_execution names one or more subjects",
        ));
    }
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
    let plan = work_plan(&stored.canonical)?;
    // NOTE: PROC 2.0.0 draft, "Execution operations": create_execution is refused for a definition not in published or release_candidate.
    let loaded = match plan
        .description
        .as_deref()
        .map(|d| d.lifecycle_state.as_str())
    {
        Some("published" | "release_candidate") => Loaded::Usable,
        _ => Loaded::NotUsable,
    };
    let time_zone = time_zone(&api, body.time_zone)?;
    let mut resolved = Vec::with_capacity(body.subjects.len());
    for subject in &body.subjects {
        resolved.push(resolve(&api, &principal, &plan.subject_kind, subject).await?);
    }
    let parameters = supplied(body.parameters)?;
    let at = api.now().await?;
    let who = caller(&principal);
    let content_hash = hex::encode(hash);
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let mut executions = Vec::with_capacity(resolved.len());
    for (subject, (ehr, key)) in body.subjects.iter().zip(resolved) {
        let execution_id = Uuid::new_v4();
        executor::create_in(
            &mut tx,
            &Creating {
                definition: &plan,
                content_hash: &content_hash,
                loaded,
                manifest: None,
                modules: None,
                subject_kind: &plan.subject_kind,
                subject,
                ehr_id: ehr,
                time_zone: &time_zone,
                encounter: body.encounter.clone(),
                based_on: body.based_on.clone(),
                part_of: None,
                parameters: &parameters,
                uid: HierObjectId::from(execution_id),
                history_head: HierObjectId::from(Uuid::nil()),
                act: Act {
                    caller: &who,
                    at: &at,
                    reason: None,
                },
            },
            Recording {
                data_category: DATA_CATEGORY,
                subject: key.as_ref(),
                service: Some(api.service.client_id()),
            },
        )
        .await
        .map_err(executor_error)?;
        executions.push(execution_id.to_string());
    }
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    Ok((StatusCode::CREATED, Json(Created { executions })).into_response())
}

/// `activate` of a `planned` execution.
///
/// # Errors
///
/// [`Kind::NotFound`] for no such execution or one the caller may not
/// read, [`Kind::Refused`] for one that is not `planned` or a halted
/// definition, [`Kind::Unprocessable`] for a definition whose
/// `timeline_origin` the engine does not evaluate, [`Kind::CdrFailed`] and
/// [`Kind::StoreUnavailable`].
pub async fn activate(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let execution_id = uid(&text)?;
    let key = api.execution_key(&principal, execution_id).await?;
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
    let plan = work_plan(&canonical)?;
    let stored = execution::work_plan(&mut conn, execution_id, key.as_ref())
        .await
        .map_err(|error| ApiError::store(&error))?;
    drop(conn);
    if plan.timeline_origin.is_some() && stored.record.timeline_origin.is_none() {
        // TODO(#727): evaluate WORK_PLAN.timeline_origin at activation.
        return Err(ApiError::new(
            Kind::Unprocessable,
            "the definition's timeline_origin is not evaluated at activation; set it with update_execution first",
        ));
    }
    let at = api.now().await?;
    let who = caller(&principal);
    executor::activate(
        api.store.pool(),
        api.service.cdr(),
        execution_id,
        &plan,
        None,
        Act {
            caller: &who,
            at: &at,
            reason: None,
        },
        Recording {
            data_category: DATA_CATEGORY,
            subject: key.as_ref(),
            service: Some(api.service.client_id()),
        },
    )
    .await
    .map_err(executor_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// A record with the row version a later write compares.
#[derive(Debug, Serialize)]
struct Versioned<T> {
    row_version: i64,
    record: T,
}

impl<T> From<Stored<T>> for Versioned<T> {
    fn from(stored: Stored<T>) -> Self {
        Self {
            row_version: stored.row_version,
            record: stored.record,
        }
    }
}

/// The answer of `get_execution`.
#[derive(Debug, Serialize)]
struct Execution {
    work_plan: Versioned<WorkPlanExecution>,
    task_plan_executions: Vec<Versioned<TaskPlanExecution>>,
    item_executions: Vec<Versioned<ItemExecution>>,
}

/// `get_execution`: the work plan execution with its plan and item
/// executions the caller may see.
///
/// # Errors
///
/// [`Kind::NotFound`] for no such execution or one the caller may not
/// read, [`Kind::CdrFailed`] and [`Kind::StoreUnavailable`].
pub async fn get(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Json<impl Serialize>, ApiError> {
    let execution_id = uid(&text)?;
    let key = api.execution_key(&principal, execution_id).await?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let (_, item_keys) = execution::sealing_keys(&mut conn, execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    drop(conn);
    let keys = api.readable_keys(&principal, item_keys).await?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let work_plan = execution::work_plan(&mut conn, execution_id, key.as_ref())
        .await
        .map_err(|error| ApiError::store(&error))?;
    let plans = execution::plans(&mut conn, execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let items = execution::items_opened(&mut conn, execution_id, &keys)
        .await
        .map_err(|error| ApiError::store(&error))?;
    Ok(Json(Execution {
        work_plan: work_plan.into(),
        task_plan_executions: plans.into_iter().map(Versioned::from).collect(),
        item_executions: items.into_iter().map(Versioned::from).collect(),
    }))
}

/// One event of `read_history`.
#[derive(Debug, Serialize)]
struct Event {
    sequence: i64,
    event: ExecutionEvent,
}

/// `read_history`: the execution's events the caller may see, in sequence
/// order.
///
/// # Errors
///
/// [`Kind::NotFound`] for no such execution or one the caller may not
/// read, [`Kind::CdrFailed`] and [`Kind::StoreUnavailable`].
pub async fn history(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Json<impl Serialize>, ApiError> {
    let execution_id = uid(&text)?;
    api.execution_key(&principal, execution_id).await?;
    let rows = history::rows(api.store.pool(), execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let key_ids: std::collections::BTreeSet<Uuid> =
        rows.iter().filter_map(|row| row.key_id).collect();
    let keys = api.readable_keys(&principal, key_ids).await?;
    let mut events = Vec::with_capacity(rows.len());
    for row in &rows {
        let body = match (row.key_id, &row.seal_algorithm) {
            (Some(key_id), Some(algorithm)) => {
                // NOTE: docs/architecture.md section 11.1: an event of a patient the caller does not read is absent from the answer.
                let Some(key) = keys.get(&key_id) else {
                    continue;
                };
                key.open(history::BODY_COLUMN, algorithm, &row.body)
                    .map_err(|error| ApiError::store(&error))?
                    .to_vec()
            }
            _ => row.body.clone(),
        };
        let event = history::decode(&row.event_kind, &body)
            .map_err(|error| ApiError::store(&error))?
            .ok_or_else(|| {
                ApiError::new(
                    Kind::StoreUnavailable,
                    "a history row is no execution event",
                )
            })?;
        events.push(Event {
            sequence: row.seq,
            event,
        });
    }
    Ok(Json(events))
}
