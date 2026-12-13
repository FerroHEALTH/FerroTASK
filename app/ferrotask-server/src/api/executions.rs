// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The work plan execution routes, through the store's executor.
//!
//! They are the PROC 2.0.0 draft's `create_execution` (`POST
//! /ehr/{ehr_id}/work_plan_execution` for an individual subject, `POST
//! /work_plan_execution` for a group), `get_execution`, `activate` (a `POST`
//! of `UPDATE_EXECUTION_STATUS` to `/work_plan_execution/{uid}/status`) and
//! `read_history` ("Execution operations"; `docs/architecture.md` sections
//! 7.2, 8.4 and 11.1).
//!
//! An individual subject's execution is made under the EHR its path names,
//! which the caller must read, and is sealed under that EHR's subject key.
//! A read opens each sealed record only under the key of an EHR the caller
//! reads: an execution whose own record the caller may not read answers
//! `404`, and an item or event of another patient the caller may not read
//! is absent from the answer.

use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::http::HeaderMap;
use axum::response::Response;
use ferrohealth_smart::openehr::smart_scopes::Permission;
use ferrotask_engine::cdr::{CdrPort, EhrId};
use ferrotask_engine::execution::{Act, Caller, Concept, Ending, Loaded, Source, Work};
use ferrotask_engine::focus::{self, Resolution};
use ferrotask_engine::lifecycle::Commits;
use ferrotask_engine::perform;
use ferrotask_engine::phase::{Create as Creating, Supplied};
use ferrotask_store::control;
use ferrotask_store::execution::{self, Stored};
use ferrotask_store::executor::{self, Replacing};
use ferrotask_store::history;
use ferrotask_store::library;
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_proc::draft::proc_2_0::definition::definition_id::DefinitionId;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;
use openehr_proc::draft::proc_2_0::execution::item_execution::ItemExecution;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::execution::task_plan_execution::TaskPlanExecution;
use openehr_proc::draft::proc_2_0::execution::work_plan_execution::WorkPlanExecution;
use openehr_proc::draft::proc_2_0::history::execution_event::ExecutionEvent;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::binding::{self, Created, Page, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Api, DATA_CATEGORY, Principal, Shared, executor_error, not_found, uid};
use crate::settings::rights::Role;
use crate::smart::table::Family;

/// One parameter value of a `create_execution`, the binding's
/// `PARAMETER_VALUE`.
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

/// A `create_execution` for one subject, the binding's
/// `CREATE_WORK_PLAN_EXECUTION`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    /// The loaded work plan definition.
    pub definition: DefinitionId,
    /// The subject, an identifier only; under `/ehr/{ehr_id}` absent means
    /// the EHR's subject.
    pub subject: Option<PartyProxy>,
    /// The IANA time zone; absent, the deployment's default.
    pub time_zone: Option<String>,
    /// The parameter values.
    #[serde(default)]
    pub parameters: Vec<Parameter>,
    /// The encounter.
    pub encounter: Option<ObjectRef>,
    /// The authorising entries.
    pub based_on: Option<Vec<LocatableRef>>,
    /// The running execution this one replaces (`replace_execution`), at the
    /// entity tag `If-Match` names.
    pub replaces: Option<HierObjectId>,
    /// The coded reason of a replacement.
    pub reason: Option<DvCodedText>,
}

/// A status change of a work plan execution, the binding's
/// `UPDATE_EXECUTION_STATUS`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateStatus {
    /// The status asked for.
    pub to_status: ExecutionStatus,
    /// The coded reason.
    pub reason: Option<DvCodedText>,
}

/// The body of a created record under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: String,
}

/// The body of a created event under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
pub(crate) struct EventIdentifier {
    pub(crate) work_plan_execution: String,
    pub(crate) sequence: i64,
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
        .map_err(|_not_a_plan| ApiError::new(proc::DEFINITION, "the definition is no WORK_PLAN"))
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
#[expect(
    clippy::disallowed_types,
    reason = "the parameter's value, the JSON value the generated CONTEXT_VALUE.value holds"
)]
fn supplied(parameters: Vec<Parameter>) -> Result<Vec<Supplied>, ApiError> {
    parameters
        .into_iter()
        .map(|parameter| {
            let value: serde_json::Value = serde_json::from_str(parameter.value.get())
                .map_err(|_unread| ApiError::new(proc::REQUEST, "a parameter value is no JSON"))?;
            Ok(Supplied {
                name: parameter.name,
                r#type: parameter.r#type,
                value,
            })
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
    let resolution = focus::resolve(&principal.cdr, Some(ObjectRef::PartyRef(reference)))
        .await
        .map_err(|error| match error {
            focus::ReachedError::Cdr(error) => ApiError::cdr(&error),
            error => ApiError::new(proc::SUBJECT, error.to_string()),
        })?;
    let Resolution::Patient { ehr, .. } = resolution else {
        return Err(ApiError::new(
            proc::SUBJECT,
            "the individual subject's EHR cannot be resolved",
        ));
    };
    Ok(ehr)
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

/// The loaded work plan `definition` names, with its content hash.
async fn definition(
    api: &Api,
    definition: &DefinitionId,
) -> Result<([u8; 32], WorkPlan), ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let stored = library::by_declared_id(&mut conn, history::ArtefactKind::Tp, &definition.value)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| {
            ApiError::new(
                proc::DEFINITION,
                "no definition is loaded under the identifier",
            )
        })?;
    Ok((stored.content_hash, work_plan(&stored.canonical)?))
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

/// Where a new execution is made: under an individual subject's EHR, or
/// for a group subject.
enum Target {
    /// The EHR the path names, with its subject key.
    Ehr(HierObjectId, SubjectKey),
    /// A group subject.
    Group,
}

/// Whether `plan` may be executed: in `published` or `release_candidate`.
fn usable(plan: &WorkPlan) -> Loaded {
    // NOTE: PROC 2.0.0 draft, "Execution operations": create_execution and replace_execution are refused for a definition not in published or release_candidate.
    match plan
        .description
        .as_deref()
        .map(|d| d.lifecycle_state.as_str())
    {
        Some("published" | "release_candidate") => Loaded::Usable,
        _ => Loaded::NotUsable,
    }
}

/// Makes the execution `body` asks for at `target`, and answers it.
async fn make(
    api: &Api,
    principal: &Principal,
    headers: &HeaderMap,
    body: Create,
    target: Target,
) -> Result<Response, ApiError> {
    let (hash, plan) = definition(api, &body.definition).await?;
    if let Some(old) = body.replaces.clone() {
        return replace(api, principal, headers, &body, &old, (hash, plan), target).await;
    }
    let prepared = prepare(api, principal, body, (hash, plan), target).await?;
    let at = api.now().await?;
    let who = caller(principal);
    executor::create(
        api.store.pool(),
        &prepared.creating(Act {
            caller: &who,
            at: &at,
            reason: None,
        }),
        Recording {
            data_category: DATA_CATEGORY,
            subject: prepared.key.as_ref(),
            service: Some(api.service.client_id()),
            keyring: Some(&api.keyring),
        },
    )
    .await
    .map_err(executor_error)?;
    let execution_id = prepared.execution_id;
    let stored = api
        .work_plan_of(execution_id, prepared.key.as_ref())
        .await?;
    let location = match &prepared.ehr {
        Some(ehr) => format!("/ehr/{}/work_plan_execution/{execution_id}", ehr.value()),
        None => format!("/work_plan_execution/{execution_id}"),
    };
    Ok(Created {
        location,
        tag: Some(Tag::new(execution_id, stored.row_version)),
        identifier: Identifier {
            uid: execution_id.to_string(),
        },
        representation: stored.record,
    }
    .answer(Prefer::of(headers)))
}

/// An execution ready to be created: everything `create_execution` reads,
/// checked against the definition and the target.
pub(crate) struct Prepared {
    plan: WorkPlan,
    content_hash: String,
    loaded: Loaded,
    subject: PartyProxy,
    ehr: Option<HierObjectId>,
    pub(crate) key: Option<SubjectKey>,
    time_zone: String,
    parameters: Vec<Supplied>,
    encounter: Option<ObjectRef>,
    based_on: Option<Vec<LocatableRef>>,
    pub(crate) execution_id: Uuid,
}

impl Prepared {
    /// The engine's creation of this execution by `act`.
    pub(crate) fn creating<'a>(&'a self, act: Act<'a>) -> Creating<'a> {
        Creating {
            definition: &self.plan,
            content_hash: &self.content_hash,
            loaded: self.loaded,
            manifest: None,
            modules: None,
            subject_kind: &self.plan.subject_kind,
            subject: &self.subject,
            ehr_id: self.ehr.clone(),
            time_zone: &self.time_zone,
            encounter: self.encounter.clone(),
            based_on: self.based_on.clone(),
            part_of: None,
            parameters: &self.parameters,
            uid: HierObjectId::from(self.execution_id),
            history_head: HierObjectId::from(Uuid::nil()),
            act,
        }
    }
}

/// Checks `body` against its definition `plan` and the target, and
/// prepares the execution.
async fn prepare(
    api: &Api,
    principal: &Principal,
    body: Create,
    (hash, plan): ([u8; 32], WorkPlan),
    target: Target,
) -> Result<Prepared, ApiError> {
    let individual = matches!(plan.subject_kind, SubjectKind::Individual);
    let (ehr, key, subject) = match target {
        Target::Ehr(ehr, key) => {
            if !individual {
                return Err(ApiError::new(
                    proc::SUBJECT,
                    "a group subject's execution is made at /work_plan_execution",
                ));
            }
            let subject = match body.subject {
                Some(subject) => {
                    if ehr_of(principal, &subject).await?.value() != ehr.value() {
                        return Err(ApiError::new(
                            proc::SUBJECT,
                            "the subject is not the subject of the EHR the path names",
                        ));
                    }
                    subject
                }
                // NOTE: openEHR RM 1.2, PARTY_SELF: with no external_ref it names the subject of the EHR.
                None => PartyProxy::PartySelf(PartySelf { external_ref: None }),
            };
            (Some(ehr), Some(key), subject)
        }
        Target::Group => {
            if individual {
                return Err(ApiError::new(
                    proc::SUBJECT,
                    "an individual subject's execution is made under its EHR",
                ));
            }
            let subject = body.subject.ok_or_else(|| {
                ApiError::new(proc::SUBJECT, "a group execution names its subject")
            })?;
            (None, None, subject)
        }
    };
    Ok(Prepared {
        loaded: usable(&plan),
        time_zone: time_zone(api, body.time_zone)?,
        parameters: supplied(body.parameters)?,
        content_hash: hex::encode(hash),
        plan,
        subject,
        ehr,
        key,
        encounter: body.encounter,
        based_on: body.based_on,
        execution_id: Uuid::new_v4(),
    })
}

/// Prepares the creation `body` of a change set: an individual subject's
/// under the EHR the CDR resolves for it, which the caller must read, and a
/// group subject's as itself.
///
/// # Errors
///
/// As [`create`] and [`create_group`].
pub(crate) async fn prepare_member(
    api: &Api,
    principal: &Principal,
    body: Create,
) -> Result<Prepared, ApiError> {
    if body.replaces.is_some() {
        return Err(ApiError::new(
            proc::PARAMETER,
            "a change set creates executions and replaces none",
        ));
    }
    let (hash, plan) = definition(api, &body.definition).await?;
    let target = if matches!(plan.subject_kind, SubjectKind::Individual) {
        let subject = body.subject.as_ref().ok_or_else(|| {
            ApiError::new(proc::SUBJECT, "a change set's creation names its subject")
        })?;
        let ehr = ehr_of(principal, subject).await?;
        principal.covers(
            Family::Execution,
            Permission::Create,
            &body.definition.value,
            Some(ehr.value()),
        )?;
        let key = subject::key_for(api.store.pool(), ehr.value(), &api.lookup, &api.kek)
            .await
            .map_err(|error| ApiError::store(&error))?;
        Target::Ehr(ehr, key)
    } else {
        principal.covers(
            Family::Execution,
            Permission::Create,
            &body.definition.value,
            None,
        )?;
        Target::Group
    };
    prepare(api, principal, body, (hash, plan), target).await
}

/// `replace_execution`: the running execution `old`, read at the entity tag
/// `If-Match` names, is abandoned for a new one of the newer definition
/// `body` names (PROC 2.0.0 draft, "Running executions and new definition
/// versions"), made at `target`.
async fn replace(
    api: &Api,
    principal: &Principal,
    headers: &HeaderMap,
    body: &Create,
    old: &HierObjectId,
    (hash, plan): ([u8; 32], WorkPlan),
    target: Target,
) -> Result<Response, ApiError> {
    let old_id = execution::uuid(old)
        .map_err(|_not_uuid| ApiError::new(proc::REQUEST, "replaces is no UUID"))?;
    let key = api.execution_key(principal, old_id).await?;
    let before = api.work_plan_of(old_id, key.as_ref()).await?;
    authorised(principal, &before.record)?;
    Tag::new(old_id, before.row_version).check(headers)?;
    let path_ehr = match &target {
        Target::Ehr(ehr, _) => {
            if before.record.ehr_id.as_ref().map(HierObjectId::value) != Some(ehr.value()) {
                return Err(ApiError::new(
                    proc::SUBJECT,
                    "the replaced execution is no execution of the EHR the path names",
                ));
            }
            Some(ehr.value().to_owned())
        }
        Target::Group => None,
    };
    let loaded = usable(&plan);
    let read = |value: &str| {
        ferrotask_tp::id::definition_id(value).map_err(|_unread| {
            ApiError::new(proc::DEFINITION, "a definition identifier does not read")
        })
    };
    let (was, now) = (
        read(&before.record.definition.value)?,
        read(&plan.definition_id.value)?,
    );
    let concept =
        if was.namespace == now.namespace && was.class == now.class && was.concept == now.concept {
            Concept::Same
        } else {
            Concept::Other
        };
    let running = api.running(old_id, key).await?;
    let at = api.now().await?;
    let who = caller(principal);
    let new = executor::replace(
        api.store.pool(),
        Replacing {
            execution: old_id,
            definition: &plan.definition_id,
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
        &|task: &TaskExecution| running.classify(task),
        running.recording(api),
    )
    .await
    .map_err(executor_error)?;
    let stored = api.work_plan_of(new, running.key.as_ref()).await?;
    let location = match path_ehr {
        Some(ehr) => format!("/ehr/{ehr}/work_plan_execution/{new}"),
        None => format!("/work_plan_execution/{new}"),
    };
    Ok(Created {
        location,
        tag: Some(Tag::new(new, stored.row_version)),
        identifier: Identifier {
            uid: new.to_string(),
        },
        representation: stored.record,
    }
    .answer(Prefer::of(headers)))
}

/// `create_execution` for an individual subject, under the EHR the path
/// names.
///
/// # Errors
///
/// [`proc::REQUEST`] for a body that does not read, [`proc::NOT_FOUND`] for
/// an EHR the caller does not read, [`proc::DEFINITION`] for no such work
/// plan, [`proc::SUBJECT`] for a group definition or a subject of another
/// EHR, [`proc::ZONE`] and [`proc::PARAMETER`] for a time zone or a
/// parameter the draft refuses, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn create(
    api: Shared,
    principal: Principal,
    Path(ehr_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let body: Create = binding::json(&body)?;
    let ehr = HierObjectId::new(ehr_id)
        .map_err(|_not_an_id| ApiError::new(proc::REQUEST, "the EHR id is no HIER_OBJECT_ID"))?;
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

/// `create_execution` for a group subject.
///
/// # Errors
///
/// As [`create`], with [`proc::SUBJECT`] for an individual definition or no
/// subject.
pub async fn create_group(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let body: Create = binding::json(&body)?;
    principal.authorise(&body.definition.value, None)?;
    make(&api, &principal, &headers, body, Target::Group).await
}

/// The sequence of the first event of `kind` appended to the execution's
/// history after `after`, which `matches`, opened under `key`.
pub(crate) async fn appended(
    api: &Api,
    execution_id: Uuid,
    after: i64,
    kind: &str,
    key: Option<&SubjectKey>,
    matches: impl Fn(&ExecutionEvent) -> bool,
) -> Result<Option<i64>, ApiError> {
    let rows = history::rows(api.store.pool(), execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    for row in rows
        .iter()
        .filter(|row| row.seq > after && row.event_kind == kind)
    {
        if let Some(event) = open(row, key)?
            && matches(&event)
        {
            return Ok(Some(row.seq));
        }
    }
    Ok(None)
}

/// Makes the move of the execution `execution_id` from `from` to `to`,
/// each pair its draft operation.
async fn move_status(
    api: &Api,
    principal: &Principal,
    execution_id: Uuid,
    (from, to): (&ExecutionStatus, &ExecutionStatus),
    expected: i64,
    running: &Running,
    act: Act<'_>,
) -> Result<(), ApiError> {
    let recording = running.recording(api);
    let classify = |task: &TaskExecution| running.classify(task);
    match (from, to) {
        (ExecutionStatus::Planned, ExecutionStatus::Active) => executor::activate(
            api.store.pool(),
            api.service.cdr(),
            execution_id,
            Some(expected),
            &running.plan,
            act,
            recording,
        )
        .await
        .map(|_| ()),
        (ExecutionStatus::Active, ExecutionStatus::Suspended) => control::suspend(
            api.store.pool(),
            api.service.cdr(),
            execution_id,
            &classify,
            act,
            recording,
        )
        .await
        .map(|_| ()),
        (ExecutionStatus::Suspended, ExecutionStatus::Active) => control::resume(
            api.store.pool(),
            api.service.cdr(),
            execution_id,
            &classify,
            act,
            recording,
        )
        .await
        .map(|_| ()),
        (_, ExecutionStatus::Cancelled) => executor::end(
            api.store.pool(),
            execution_id,
            &Ending::Cancel,
            &classify,
            act,
            recording,
        )
        .await
        .map(|_| ()),
        (_, ExecutionStatus::Abandoned) => executor::end(
            api.store.pool(),
            execution_id,
            &Ending::Abandon,
            &classify,
            act,
            recording,
        )
        .await
        .map(|_| ()),
        (_, ExecutionStatus::EnteredInError) => control::mark_in_error(
            api.store.pool(),
            execution_id,
            &classify,
            principal.person.holds(Role::RecordCorrector),
            act,
            recording,
        )
        .await
        .map(|_| ()),
        _ => {
            return Err(ApiError::new(
                proc::STATE,
                "the binding offers no such move from the execution's current status",
            ));
        }
    }
    .map_err(executor_error)
}

/// Whether `event` is a status change of the work plan execution
/// `execution_id` itself.
fn status_of(event: &ExecutionEvent, execution_id: Uuid) -> bool {
    use openehr_proc::draft::proc_2_0::history::execution_status_event::ExecutionStatusEvent;
    let ExecutionEvent::ExecutionStatusEvent(event) = event else {
        return false;
    };
    let target = match event.as_ref() {
        ExecutionStatusEvent::ExecutionStatusEvent(data) => &data.target,
        _ => return false,
    };
    execution::uuid(target).is_ok_and(|uid| uid == execution_id)
}

/// An execution the caller reads, with its definition.
pub(crate) struct Running {
    /// The execution's sealing key, when it has one.
    pub(crate) key: Option<SubjectKey>,
    /// Its definition.
    pub(crate) plan: WorkPlan,
    /// The task definitions its tasks refine.
    pub(crate) refined:
        Vec<openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition>,
}

impl Running {
    /// The recording of the caller's act on the execution.
    pub(crate) fn recording<'a>(&'a self, api: &'a Api) -> Recording<'a> {
        Recording {
            data_category: DATA_CATEGORY,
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
        let (_, canonical) = library::definition_of(&mut conn, execution_id)
            .await
            .map_err(|error| ApiError::store(&error))?
            .ok_or_else(not_found)?;
        let plan = work_plan(&canonical)?;
        let refined = ferrotask_store::timing::task_definitions(&mut conn, &plan)
            .await
            .map_err(executor_error)?;
        Ok(Running { key, plan, refined })
    }
}

/// The newest sequence of the execution's history, `0` for none.
pub(crate) async fn head(api: &Api, execution_id: Uuid) -> Result<i64, ApiError> {
    Ok(history::rows(api.store.pool(), execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .last()
        .map_or(0, |row| row.seq))
}

/// The event of `row`, opened under `key` when it is sealed; `None` for a
/// row sealed under another key.
fn open(row: &history::Row, key: Option<&SubjectKey>) -> Result<Option<ExecutionEvent>, ApiError> {
    let body = match (row.key_id, &row.seal_algorithm, key) {
        (Some(_), Some(algorithm), Some(key)) => key
            .open(history::BODY_COLUMN, algorithm, &row.body)
            .map_err(|error| ApiError::store(&error))?
            .to_vec(),
        (Some(_), _, _) => return Ok(None),
        _ => row.body.clone(),
    };
    history::decode(&row.event_kind, &body)
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "a history row is no execution event"))
        .map(Some)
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
    let body: UpdateStatus = binding::json(&body)?;
    let from = head(&api, execution_id).await?;
    let running = api.running(execution_id, key).await?;
    let at = api.now().await?;
    let who = caller(&principal);
    let act = Act {
        caller: &who,
        at: &at,
        reason: body.reason.as_ref(),
    };
    move_status(
        &api,
        &principal,
        execution_id,
        (&before.record.status, &body.to_status),
        before.row_version,
        &running,
        act,
    )
    .await?;
    let sequence = appended(
        &api,
        execution_id,
        from,
        "EXECUTION_STATUS_EVENT",
        running.key.as_ref(),
        |event| status_of(event, execution_id),
    )
    .await?
    .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the status change recorded no event"))?;
    let after = api.work_plan_of(execution_id, running.key.as_ref()).await?;
    Ok(Created {
        location: format!("/work_plan_execution/{execution_id}/history/{sequence}"),
        tag: Some(Tag::new(execution_id, after.row_version)),
        identifier: EventIdentifier {
            work_plan_execution: execution_id.to_string(),
            sequence,
        },
        representation: after.record,
    }
    .answer(Prefer::of(&headers)))
}

/// A work plan execution with its records resolved, the binding's
/// `EXECUTION_TREE`.
#[derive(Debug, Serialize)]
struct ExecutionTree {
    work_plan_execution: WorkPlanExecution,
    task_plan_executions: Vec<TaskPlanExecution>,
    item_executions: Vec<ItemExecution>,
}

/// The answer of `get_execution` for `execution_id`, held to `ehr` when the
/// path names one.
async fn read_execution(
    api: &Api,
    principal: &Principal,
    execution_id: Uuid,
    ehr: Option<&str>,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let key = api.execution_key(principal, execution_id).await?;
    let stored = api.work_plan_of(execution_id, key.as_ref()).await?;
    if let Some(ehr) = ehr
        && stored.record.ehr_id.as_ref().map(HierObjectId::value) != Some(ehr)
    {
        return Err(not_found());
    }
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
    let (_, item_keys) = execution::sealing_keys(&mut conn, execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    drop(conn);
    let keys = api.readable_keys(principal, item_keys).await?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let plans = execution::plans(&mut conn, execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let items = execution::items_opened(&mut conn, execution_id, &keys)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let tree = ExecutionTree {
        work_plan_execution: stored.record,
        task_plan_executions: plans.into_iter().map(|plan| plan.record).collect(),
        item_executions: items.into_iter().map(|item| item.record).collect(),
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
    read_execution(&api, &principal, uid(&text)?, None, &headers).await
}

/// `get_execution` under the EHR the path names, which answers `404` for
/// an execution of another EHR.
///
/// # Errors
///
/// As [`get`].
pub async fn get_in_ehr(
    api: Shared,
    principal: Principal,
    Path((ehr_id, text)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    read_execution(&api, &principal, uid(&text)?, Some(&ehr_id), &headers).await
}

/// One entry of an execution's history as a caller reads it: the event, or
/// the placeholder of one sealed under an erased subject's key.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum Entry {
    /// An event the caller may see.
    Event(ExecutionEvent),
    /// An event whose subject was erased: its sequence, class and time.
    Erased(Placeholder),
}

/// The placeholder of an event sealed under an erased subject's key, which
/// carries no payload (`docs/architecture.md` section 8.5).
#[derive(Debug, Serialize)]
pub(crate) struct Placeholder {
    #[serde(rename = "_type")]
    kind: String,
    sequence: i64,
    time: String,
    erased: bool,
}

impl Entry {
    /// The entry's sequence number.
    pub(crate) fn sequence(&self) -> i64 {
        match self {
            Self::Event(event) => history::sequence(event),
            Self::Erased(erased) => erased.sequence,
        }
    }
}

/// The history of the execution the caller may see, in sequence order.
pub(crate) async fn events(
    api: &Api,
    principal: &Principal,
    execution_id: Uuid,
) -> Result<Vec<Entry>, ApiError> {
    let key = api.execution_key(principal, execution_id).await?;
    let stored = api.work_plan_of(execution_id, key.as_ref()).await?;
    authorised(principal, &stored.record)?;
    let rows = history::rows(api.store.pool(), execution_id)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let sealed: Vec<Uuid> = rows
        .iter()
        .filter_map(|row| row.key_id)
        .collect::<std::collections::BTreeSet<Uuid>>()
        .into_iter()
        .collect();
    let erased = subject::erased(api.store.pool(), &sealed)
        .await
        .map_err(|error| ApiError::store(&error))?;
    let keys = api
        .readable_keys(principal, sealed.into_iter().filter(|key_id| !erased.contains(key_id)))
        .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        if row.key_id.is_some_and(|key_id| erased.contains(&key_id)) {
            // NOTE: docs/architecture.md section 8.5: an erased subject's event stays in the chain as ciphertext and reads as a placeholder.
            entries.push(Entry::Erased(Placeholder {
                kind: row.event_kind.clone(),
                sequence: row.seq,
                time: jiff::Timestamp::from_microsecond(row.recorded_at_micros)
                    .map_err(|error| ApiError::store(&error))?
                    .to_string(),
                erased: true,
            }));
            continue;
        }
        // NOTE: docs/architecture.md section 11.1: an event of a patient the caller does not read is absent from the answer.
        let key = row.key_id.and_then(|key_id| keys.get(&key_id));
        if let Some(event) = open(row, key)? {
            entries.push(Entry::Event(event));
        }
    }
    Ok(entries)
}

/// `read_history`: the execution's events the caller may see, in sequence
/// order, from `from_sequence` to `to_sequence` or within the history
/// segment `segment`, paged by `offset` and `fetch`.
///
/// # Errors
///
/// [`proc::REQUEST`] for paging that does not read, [`proc::NOT_FOUND`]
/// for no such execution or one the caller may not read, [`proc::CDR`] and
/// [`proc::UNAVAILABLE`].
pub async fn history(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let page = Page::of(query.as_deref())?;
    let execution_id = uid(&text)?;
    let (mut from, mut to) = (i64::MIN, i64::MAX);
    for (name, value) in
        url::form_urlencoded::parse(query.as_deref().unwrap_or_default().as_bytes())
    {
        let sequence = || {
            value.parse::<i64>().map_err(|_not_a_number| {
                ApiError::new(proc::REQUEST, format!("{name} is no integer"))
            })
        };
        match name.as_ref() {
            "from_sequence" => from = from.max(sequence()?),
            "to_sequence" => to = to.min(sequence()?),
            "segment" => {
                let segment = history::segment_of(api.store.pool(), uid(&value)?)
                    .await
                    .map_err(|error| ApiError::store(&error))?
                    .filter(|segment| {
                        segment.work_plan_execution.value() == execution_id.to_string()
                    })
                    .ok_or_else(not_found)?;
                from = from.max(segment.first_sequence);
                to = to.min(segment.last_sequence.unwrap_or(i64::MAX));
            }
            "offset" | "fetch" => {}
            _ => {
                return Err(ApiError::new(
                    proc::REQUEST,
                    format!("read_history takes no parameter {name}"),
                ));
            }
        }
    }
    let events = events(&api, &principal, execution_id)
        .await?
        .into_iter()
        .filter(|entry| (from..=to).contains(&entry.sequence()))
        .collect();
    Ok(binding::read(&page.apply(events), None))
}

/// One event of the execution's history by its sequence number.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such event or one the caller may not read,
/// [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn event(
    api: Shared,
    principal: Principal,
    Path((text, sequence)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let sequence: i64 = sequence
        .parse()
        .map_err(|_not_a_number| ApiError::new(proc::REQUEST, "the sequence is no integer"))?;
    let events = events(&api, &principal, uid(&text)?).await?;
    let event = events
        .into_iter()
        .find(|entry| entry.sequence() == sequence)
        .ok_or_else(not_found)?;
    Ok(binding::read(&event, None))
}
