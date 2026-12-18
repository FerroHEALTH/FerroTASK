// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The work plan execution routes, through the store's executor.
//!
//! They are the PROC 2.0.0 draft's `create_execution` (`POST
//! /work_plan_execution`, for an individual subject with the EHR in
//! `openehr-ehr-id`, for a group with the subject in the body),
//! `get_execution`, `activate` (a `POST`
//! of `UPDATE_EXECUTION_STATUS` to `/work_plan_execution/{uid}/status`) and
//! `read_history` ("Execution operations"; `docs/architecture.md` sections
//! 7.2, 8.4 and 11.1).
//!
//! An individual subject's execution is made under the EHR
//! `openehr-ehr-id` names, which the caller must read, and is sealed under that EHR's subject key.
//! A read opens each sealed record only under the key of an EHR the caller
//! reads: an execution whose own record the caller may not read answers
//! `404`, and an item or event of another patient the caller may not read
//! is absent from the answer.

pub(crate) mod recorded;

use prepared::{Target, make};
pub(crate) mod prepared;

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::HeaderMap;
use axum::response::Response;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_engine::execution::{Act, Caller, Ending, Loaded, Source, Work};
use ferrotask_engine::governance::Deployment;
use ferrotask_engine::lifecycle::Commits;
use ferrotask_engine::perform;
use ferrotask_engine::phase::Supplied;
use ferrotask_store::control;
use ferrotask_store::deployment::Deployed;
use ferrotask_store::execution::{self, Stored};
use ferrotask_store::executor::{self};
use ferrotask_store::library;
use ferrotask_store::lifecycle;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde::Serialize;
use uuid::Uuid;

use openehr_proc::draft::proc_2_0::binding::create_work_plan_execution::CreateWorkPlanExecution;
use openehr_proc::draft::proc_2_0::binding::execution_tree::ExecutionTree;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::binding::update_execution_status::UpdateExecutionStatus;

use crate::api::binding::{self, Prefer, Tag};
use crate::api::error::executor::executor_error;
use crate::api::error::{ApiError, proc};
use crate::api::tasks::event_created;
use crate::api::{Api, Principal, Shared, not_found, uid};
use ferrotask_operator_api::settings::rights::Role;

/// The body of a created record under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: String,
}

/// The caller as the events of their act name them.
pub(crate) fn caller(principal: &Principal) -> Caller {
    Caller {
        source: Source::Performer,
        actor: principal.actor.clone(),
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
                    proc::ZONE,
                    "no time zone is given and the deployment names no default",
                )
            })?,
    };
    if jiff::tz::TimeZone::get(&zone).is_err() {
        return Err(ApiError::new(
            proc::ZONE,
            "the time zone is no IANA time zone name",
        ));
    }
    Ok(zone)
}

/// The parameter values as `create_execution` takes them.
fn supplied(parameters: Vec<ParameterValue>) -> Vec<Supplied> {
    parameters
        .into_iter()
        .map(|parameter| Supplied {
            name: parameter.name,
            r#type: parameter.r#type,
            value: parameter.value,
        })
        .collect()
}

/// The EHR of the individual `subject`, resolved through the CDR acting for
/// `principal`.
async fn ehr_of(principal: &Principal, subject: &PartyProxy) -> Result<HierObjectId, ApiError> {
    let PartyProxy::PartySelf(party) = subject else {
        return Err(ApiError::new(
            proc::SUBJECT,
            "an individual subject is a PARTY_SELF naming the person",
        ));
    };
    let reference = party.external_ref.as_deref().cloned().ok_or_else(|| {
        ApiError::new(
            proc::SUBJECT,
            "an individual subject names the person by external_ref",
        )
    })?;
    crate::api::subjects::ehr_of_party(principal, reference).await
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
        let (own, _items) = execution::sealed::sealing_keys(&mut conn, execution_id)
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

    /// The work plan execution `execution_id` with its row version, opened
    /// under `key`.
    pub(crate) async fn work_plan_of(
        &self,
        execution_id: Uuid,
        key: Option<&SubjectKey>,
    ) -> Result<Stored<WorkPlanExecution>, ApiError> {
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        execution::work_plan(&mut conn, execution_id, key)
            .await
            .map_err(|error| match error {
                execution::ExecutionError::Unknown => not_found(),
                error => ApiError::store(&error),
            })
    }
}

/// The loaded work plan `definition` names, with its content hash and
/// whether its lifecycle state now, its latest move or its description's,
/// lets it run.
async fn definition(
    api: &Api,
    definition: &DefinitionId,
) -> Result<([u8; 32], WorkPlan, Loaded), ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::by_declared_id(
        &mut conn,
        Some(ferrotask_operator_api::settings::schema::ArtefactKind::Tp),
        &definition.value,
    )
    .await
    .map_err(|error| ApiError::store(&error))?
    .ok_or_else(|| {
        ApiError::new(
            proc::DEFINITION,
            "no definition is loaded under the identifier",
        )
    })?;
    let plan = library::parsed(&stored.content_hash, &stored.canonical)
        .map_err(|_not_a_plan| ApiError::new(proc::DEFINITION, "the definition is no WORK_PLAN"))?;
    let state = plan
        .description
        .as_deref()
        .map(|d| d.lifecycle_state.as_str());
    if !ferrotask_tp::rules::authentication::approved(
        state,
        &stored.canonical,
        stored.authentication.as_deref(),
    ) {
        return Err(ApiError::new(
            proc::NOT_APPROVED,
            "the definition carries no approval of its digest",
        ));
    }
    let now = lifecycle::state(&mut conn, &stored.content_hash, &stored.canonical)
        .await
        .map_err(|error| ApiError::store(&error))?;
    Ok((
        stored.content_hash,
        plan.as_ref().clone(),
        prepared::usable(&now),
    ))
}

/// The live deployment of the definition version `hash`, with the version
/// read: a work plan definition is used through a deployment (the
/// governance profile, "Deployments").
///
/// # Errors
///
/// [`proc::NOT_DEPLOYABLE`] for a definition no live deployment serves,
/// one whose deployment is withdrawn, or one more than one live deployment
/// serves, and [`proc::UNAVAILABLE`] when the store does not answer.
async fn deployment_of(api: &Api, hash: &[u8; 32]) -> Result<(Deployed, Deployment), ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let found = ferrotask_store::deployment::of_artefact(&mut conn, hash)
        .await
        .map_err(|error| ApiError::store(&error))?;
    drop(conn);
    let withdrawn = found.iter().any(|(_, current)| current.withdrawn);
    let mut live = found.into_iter().filter(|(_, current)| !current.withdrawn);
    let Some((deployment, current)) = live.next() else {
        return Err(ApiError::new(
            proc::NOT_DEPLOYABLE,
            if withdrawn {
                "the definition's deployment is withdrawn"
            } else {
                "no deployment serves the definition"
            },
        ));
    };
    // NOTE: no specification governs this: our own design; with two live deployments of one definition the execution's parameters and data category are not determined, so it is refused.
    if live.next().is_some() {
        return Err(ApiError::new(
            proc::NOT_DEPLOYABLE,
            "more than one deployment serves the definition",
        ));
    }
    let settings: Deployment =
        serde_json::from_str(&current.settings).map_err(|error| ApiError::store(&error))?;
    Ok((
        Deployed {
            deployment,
            version: current.version,
        },
        settings,
    ))
}

/// The parameter values of a new execution: `given` by the request, and
/// beside them each value the deployment states for a parameter the request
/// does not name, typed as the definition declares it.
///
/// # Errors
///
/// [`proc::PARAMETER`] for a deployed value of a parameter the definition
/// does not declare.
fn parameters(
    plan: &WorkPlan,
    given: Vec<ParameterValue>,
    deployment: &Deployment,
) -> Result<Vec<Supplied>, ApiError> {
    use openehr_proc::draft::proc_2_0::definition::context_variable::ContextVariable;
    let mut parameters = supplied(given);
    for deployed in &deployment.parameters {
        if parameters.iter().any(|given| given.name == deployed.name) {
            continue;
        }
        let declared = plan
            .context
            .iter()
            .flatten()
            .find_map(|variable| match variable {
                ContextVariable::ParameterVariable(parameter)
                    if parameter.name == deployed.name =>
                {
                    Some(parameter)
                }
                _ => None,
            })
            .ok_or_else(|| {
                ApiError::new(
                    proc::PARAMETER,
                    "the deployment states a parameter the definition does not declare",
                )
            })?;
        // NOTE: governance profile, DEPLOYMENT.parameters: the values hold for every execution of the deployment, and a value the request gives itself takes precedence, as CDS admits a module's.
        parameters.push(Supplied {
            name: deployed.name.clone(),
            r#type: declared.r#type.clone(),
            value: deployed.value.clone(),
        });
    }
    Ok(parameters)
}

/// Whether `principal`'s grant covers the route on the work plan
/// execution `record`, by its definition and its EHR.
pub(crate) fn authorised(
    principal: &Principal,
    record: &WorkPlanExecution,
) -> Result<(), ApiError> {
    principal.authorise(
        &record.definition.value,
        record.ehr_id.as_ref().map(HierObjectId::value),
    )
}

/// The EHR `openehr-ehr-id` names, the patient of a request for one
/// individual subject (PROC 2.0.0 draft, "REST binding (ITS)", rule R9).
///
/// # Errors
///
/// [`proc::REQUEST`] for a header that is no `HIER_OBJECT_ID`.
pub(crate) fn named_ehr(headers: &HeaderMap) -> Result<Option<HierObjectId>, ApiError> {
    headers
        .get("openehr-ehr-id")
        .map(|value| {
            value
                .to_str()
                .ok()
                .and_then(|text| HierObjectId::new(text.to_owned()).ok())
                .ok_or_else(|| ApiError::new(proc::REQUEST, "openehr-ehr-id is no HIER_OBJECT_ID"))
        })
        .transpose()
}

/// `POST /work_plan_execution`: `create_execution`, for the individual
/// subject of the EHR `openehr-ehr-id` names or for the group subject the
/// body names.
///
/// # Errors
///
/// [`proc::REQUEST`] for a body or header that does not read,
/// [`proc::NOT_FOUND`] for an EHR the caller does not read,
/// [`proc::DEFINITION`] for no such work plan, [`proc::SUBJECT`] for a
/// subject the definition's kind refuses or of another EHR, [`proc::ZONE`]
/// and [`proc::PARAMETER`] for a time zone or a parameter the draft
/// refuses, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn create(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let body: CreateWorkPlanExecution = binding::json(&body)?;
    let Some(ehr) = named_ehr(&headers)? else {
        principal.authorise(&body.definition.value, None)?;
        return make(&api, &principal, &headers, body, Target::Group).await;
    };
    principal.authorise(&body.definition.value, Some(ehr.value()))?;
    if !principal
        .cdr
        .reads_ehr(&EhrId::new(ehr.value()))
        .await
        .map_err(|error| ApiError::cdr(&error))?
    {
        return Err(not_found());
    }
    let key = subject::key_for(api.store.pool(), ehr.value(), &api.lookup, &api.kek)
        .await
        .map_err(|error| ApiError::store(&error))?;
    make(&api, &principal, &headers, body, Target::Ehr(ehr, key)).await
}

/// Makes the move of the execution `execution_id` from `from` to `to`,
/// each pair its draft operation, and returns the sequence of its status
/// event.
async fn move_status(
    api: &Api,
    principal: &Principal,
    execution_id: Uuid,
    (from, to): (&ExecutionStatus, &ExecutionStatus),
    expected: i64,
    running: &Running,
    act: Act<'_>,
) -> Result<i64, ApiError> {
    let recording = running.recording(api);
    let classify = |task: &TaskExecution| running.classify(task);
    match (from, to) {
        (ExecutionStatus::Planned, ExecutionStatus::Active) => {
            executor::activate(
                api.store.pool(),
                api.service.cdr(),
                execution_id,
                Some(expected),
                &running.plan,
                act,
                recording,
            )
            .await
        }
        (ExecutionStatus::Active, ExecutionStatus::Suspended) => {
            control::suspend(
                api.store.pool(),
                api.service.cdr(),
                execution_id,
                &classify,
                act,
                recording,
            )
            .await
        }
        (ExecutionStatus::Suspended, ExecutionStatus::Active) => {
            control::resume(
                api.store.pool(),
                api.service.cdr(),
                execution_id,
                &classify,
                act,
                recording,
            )
            .await
        }
        (_, ExecutionStatus::Cancelled) => {
            executor::ending::end(
                api.store.pool(),
                execution_id,
                &Ending::Cancel,
                &classify,
                act,
                recording,
            )
            .await
        }
        (_, ExecutionStatus::Abandoned) => {
            executor::ending::end(
                api.store.pool(),
                execution_id,
                &Ending::Abandon,
                &classify,
                act,
                recording,
            )
            .await
        }
        (_, ExecutionStatus::EnteredInError) => {
            control::mark_in_error(
                api.store.pool(),
                execution_id,
                &classify,
                principal.person.holds(Role::RecordCorrector),
                act,
                recording,
            )
            .await
        }
        _ => {
            return Err(ApiError::new(
                proc::STATE,
                "the binding offers no such move from the execution's current status",
            ));
        }
    }
    .map_err(executor_error)
}

/// An execution the caller reads, with its definition.
pub(crate) struct Running {
    /// The execution's sealing key, when it has one.
    pub(crate) key: Option<SubjectKey>,
    /// Its definition.
    pub(crate) plan: Arc<WorkPlan>,
    /// The task definitions its tasks refine.
    pub(crate) refined:
        Vec<openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition>,
}

impl Running {
    /// The recording of the caller's act on the execution.
    pub(crate) fn recording<'a>(&'a self, api: &'a Api) -> Recording<'a> {
        Recording {
            subject: self.key.as_ref(),
            service: Some(api.service.client_id()),
            keyring: Some(&api.keyring),
        }
    }

    /// How an operation reads each open task's work: who does it, from its
    /// item's class, and whether it commits to an EHR, from its definition.
    pub(crate) fn classify(&self, task: &TaskExecution) -> (Work, Commits) {
        use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
        // NOTE: no specification governs this: our own design; an item the definition does not hold is read as a person's task that commits, under which the engine moves it least.
        let Some(item) = ferrotask_engine::phase::plan_item(&self.plan, &task.item_id) else {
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
    /// Whether the caller's grant covers the route on the work plan
    /// execution `execution_id`, sealed under `key`.
    pub(crate) async fn authorise_execution(
        &self,
        principal: &Principal,
        execution_id: Uuid,
        key: Option<&SubjectKey>,
    ) -> Result<(), ApiError> {
        let stored = self.work_plan_of(execution_id, key).await?;
        authorised(principal, &stored.record)
    }

    /// The execution `execution_id`, sealed under `key`, with its
    /// definition and the task definitions its tasks refine.
    pub(crate) async fn running(
        &self,
        execution_id: Uuid,
        key: Option<SubjectKey>,
    ) -> Result<Running, ApiError> {
        let mut conn = self
            .store
            .pool()
            .acquire()
            .await
            .map_err(|error| ApiError::store(&error))?;
        let (_, plan) = library::work_plan_of(&mut conn, execution_id)
            .await
            .map_err(|error| ApiError::store(&error))?
            .ok_or_else(not_found)?;
        let refined = ferrotask_store::timing::task_definitions(&mut conn, &[&*plan])
            .await
            .map_err(executor_error)?;
        Ok(Running { key, plan, refined })
    }
}

/// `POST /work_plan_execution/{uid}/status`: the status change the body
/// names, at the entity tag `If-Match` names. `planned` to `active` is
/// `activate`.
///
/// # Errors
///
/// [`proc::IF_MATCH`] without `If-Match`, [`proc::STALE`] for a stale one,
/// [`proc::NOT_FOUND`] for no such execution or one the caller may not
/// read, [`proc::STATE`] for a move the current status refuses or the
/// binding does not offer, [`proc::DEFINITION`] for a halted definition,
/// [`proc::PARAMETER`] for a `timeline_origin` that gives no instant,
/// [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn status(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let execution_id = uid(&text)?;
    binding::no_committer(&headers)?;
    let key = api.execution_key(&principal, execution_id).await?;
    let before = api.work_plan_of(execution_id, key.as_ref()).await?;
    authorised(&principal, &before.record)?;
    Tag::new(execution_id, before.row_version).check(&headers)?;
    let body: UpdateExecutionStatus = binding::json(&body)?;
    let running = api.running(execution_id, key).await?;
    let at = api.now().await?;
    let who = caller(&principal);
    let act = Act {
        caller: &who,
        at: &at,
        reason: body.reason.as_deref(),
    };
    let sequence = move_status(
        &api,
        &principal,
        execution_id,
        (&before.record.status, &body.to_status),
        before.row_version,
        &running,
        act,
    )
    .await?;
    let after = api.work_plan_of(execution_id, running.key.as_ref()).await?;
    Ok(event_created(
        (execution_id, sequence),
        Tag::new(execution_id, after.row_version),
        after.record,
        &headers,
    ))
}

/// The answer of `get_execution` for `execution_id`.
async fn read_execution(
    api: &Api,
    principal: &Principal,
    execution_id: Uuid,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let key = api.execution_key(principal, execution_id).await?;
    let stored = api.work_plan_of(execution_id, key.as_ref()).await?;
    authorised(principal, &stored.record)?;
    let tag = Tag::new(execution_id, stored.row_version);
    if !Prefer::of(headers).resolve_refs {
        return Ok(binding::read(&stored.record, Some(&tag)));
    }
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let (_, item_keys) = execution::sealed::sealing_keys(&mut conn, execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    drop(conn);
    let keys = api
        .readable_keys(
            principal,
            item_keys,
            &crate::worklist::reads::ReadAnswers::default(),
        )
        .await?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let plans = execution::plans(&mut conn, execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let items = execution::sealed::items_opened(&mut conn, execution_id, &keys)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let tree = ExecutionTree {
        work_plan_execution: Box::new(stored.record),
        task_plan_executions: Some(plans.into_iter().map(|plan| plan.record).collect()),
        item_executions: Some(items.into_iter().map(|item| item.record).collect()),
    };
    Ok(binding::read(&tree, Some(&tag)))
}

/// `get_execution`: the work plan execution, and under `Prefer:
/// return=representation, resolve_refs` its plan and item executions the
/// caller may see.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such execution or one the caller may not
/// read, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    read_execution(&api, &principal, uid(&text)?, &headers).await
}
