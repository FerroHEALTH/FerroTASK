// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What a creation or a replacement prepares before it writes: the
//! definition it runs, whether it may be used, and the records the engine
//! makes from it.

use super::{
    Identifier, authorised, caller, definition, deployment_of, ehr_of, parameters, time_zone,
};

use axum::http::HeaderMap;
use axum::response::Response;
use ferrohealth_smart::openehr::smart_scopes::Permission;
use ferrotask_engine::execution::{Act, Concept, Loaded};
use ferrotask_engine::phase::{Create as Creating, Supplied};
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_store::deployment::Deployed;
use ferrotask_store::execution::{self};
use ferrotask_store::executor::ending::Replacing;
use ferrotask_store::executor::{self};
use ferrotask_store::seal::SubjectKey;
use ferrotask_store::subject;
use ferrotask_store::transition::Recording;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::base_types::identification::locatable_ref::LocatableRef;
use openehr_base::v1_3::base_types::identification::object_ref::ObjectRef;
use openehr_proc::draft::proc_2_0::binding::parameter_value::ParameterValue;
use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use openehr_rm::v1_2::common::generic::party_self::PartySelf;
use uuid::Uuid;

use openehr_proc::draft::proc_2_0::binding::create_work_plan_execution::CreateWorkPlanExecution;

use crate::api::binding::{Created, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Api, Principal, executor_error};
use crate::smart::table::Family;

/// Where a new execution is made: under an individual subject's EHR, or
/// for a group subject.
pub(super) enum Target {
    /// The EHR `openehr-ehr-id` names, with its subject key.
    Ehr(HierObjectId, SubjectKey),
    /// A group subject.
    Group,
}

/// Whether `plan` may be executed: in `published` or `release_candidate`.
pub(super) fn usable(plan: &WorkPlan) -> Loaded {
    // NOTE: PROC 2.0.0 draft, "Execution operations": create_execution and replace_execution are refused for a definition not in published or release_candidate.
    match plan
        .description
        .as_deref()
        .and_then(|d| LifecycleState::named(&d.lifecycle_state))
    {
        Some(LifecycleState::Published | LifecycleState::ReleaseCandidate) => Loaded::Usable,
        _ => Loaded::NotUsable,
    }
}

/// Makes the execution `body` asks for at `target`, and answers it.
pub(super) async fn make(
    api: &Api,
    principal: &Principal,
    headers: &HeaderMap,
    body: CreateWorkPlanExecution,
    target: Target,
) -> Result<Response, ApiError> {
    let (hash, plan) = definition(api, &body.definition).await?;
    if let Some(old) = body.replaces.clone() {
        let given = body.parameters.unwrap_or_default();
        return replace(api, principal, headers, (&old, given), (hash, plan), target).await;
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
        &prepared.deployed,
        Recording {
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
    Ok(Created {
        location: format!("/work_plan_execution/{execution_id}"),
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
    /// The deployment the execution is created through.
    pub(crate) deployed: Deployed,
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
            subject_kind: self
                .plan
                .subject_kind
                .as_ref()
                .unwrap_or(&SubjectKind::Individual),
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
pub(super) async fn prepare(
    api: &Api,
    principal: &Principal,
    body: CreateWorkPlanExecution,
    (hash, plan): ([u8; 32], WorkPlan),
    target: Target,
) -> Result<Prepared, ApiError> {
    let (deployed, deployment) = deployment_of(api, &hash).await?;
    let individual = plan.subject_kind != Some(SubjectKind::Group);
    let (ehr, key, subject) = match target {
        Target::Ehr(ehr, key) => {
            if !individual {
                return Err(ApiError::new(
                    proc::SUBJECT,
                    "a group subject's execution names no openehr-ehr-id",
                ));
            }
            let subject = match body.subject {
                Some(subject) => {
                    if ehr_of(principal, &subject).await?.value() != ehr.value() {
                        return Err(ApiError::new(
                            proc::SUBJECT,
                            "the subject is not the subject of the EHR openehr-ehr-id names",
                        ));
                    }
                    *subject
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
                    "an individual subject's execution names its EHR in openehr-ehr-id",
                ));
            }
            let subject = body.subject.ok_or_else(|| {
                ApiError::new(proc::SUBJECT, "a group execution names its subject")
            })?;
            (None, None, *subject)
        }
    };
    Ok(Prepared {
        loaded: usable(&plan),
        time_zone: time_zone(api, body.time_zone)?,
        parameters: parameters(&plan, body.parameters.unwrap_or_default(), &deployment)?,
        content_hash: hex::encode(hash),
        plan,
        subject,
        ehr,
        key,
        encounter: body.encounter.map(|encounter| *encounter),
        based_on: body.based_on,
        execution_id: ferrotask_store::seal::random_id()
            .map_err(|error| ApiError::store(&error))?,
        deployed,
    })
}

/// Prepares the creation `body` of a change set: an individual subject's
/// under the EHR the CDR resolves for it, which the caller must read, and a
/// group subject's as itself.
///
/// # Errors
///
/// As [`super::create`].
pub(crate) async fn prepare_member(
    api: &Api,
    principal: &Principal,
    body: CreateWorkPlanExecution,
) -> Result<Prepared, ApiError> {
    if body.replaces.is_some() {
        return Err(ApiError::new(
            proc::PARAMETER,
            "a change set creates executions and replaces none",
        ));
    }
    let (hash, plan) = definition(api, &body.definition).await?;
    let target = if plan.subject_kind == Some(SubjectKind::Group) {
        principal.covers(
            Family::Execution,
            Permission::Create,
            &body.definition.value,
            None,
        )?;
        Target::Group
    } else {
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
    };
    prepare(api, principal, body, (hash, plan), target).await
}

/// `replace_execution`: the running execution `old`, read at the entity tag
/// `If-Match` names, is abandoned for a new one of the newer definition
/// `plan` (PROC 2.0.0 draft, "Running executions and new definition
/// versions"), made at `target` with the parameter values `given` and
/// those of the new definition's deployment, as a creation takes them.
pub(super) async fn replace(
    api: &Api,
    principal: &Principal,
    headers: &HeaderMap,
    (old, given): (&HierObjectId, Vec<ParameterValue>),
    (hash, plan): ([u8; 32], WorkPlan),
    target: Target,
) -> Result<Response, ApiError> {
    let old_id = execution::uuid(old)
        .map_err(|_not_uuid| ApiError::new(proc::REQUEST, "replaces is no UUID"))?;
    let key = api.execution_key(principal, old_id).await?;
    let before = api.work_plan_of(old_id, key.as_ref()).await?;
    authorised(principal, &before.record)?;
    Tag::new(old_id, before.row_version).check(headers)?;
    if let Target::Ehr(ehr, _) = &target
        && before.record.ehr_id.as_ref().map(HierObjectId::value) != Some(ehr.value())
    {
        return Err(ApiError::new(
            proc::SUBJECT,
            "the replaced execution is no execution of the EHR openehr-ehr-id names",
        ));
    }
    let (deployed, deployment) = deployment_of(api, &hash).await?;
    let parameters = parameters(&plan, given, &deployment)?;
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
    let new = executor::ending::replace(
        api.store.pool(),
        Replacing {
            execution: old_id,
            definition: &plan,
            parameters: &parameters,
            artefact: &hash,
            loaded,
            concept,
            manifest: None,
            modules: None,
            deployed: &deployed,
            act: Act {
                caller: &who,
                at: &at,
                reason: None,
            },
        },
        &|task: &TaskExecution| running.classify(task),
        running.recording(api),
    )
    .await
    .map_err(executor_error)?;
    let stored = api.work_plan_of(new, running.key.as_ref()).await?;
    Ok(Created {
        location: format!("/work_plan_execution/{new}"),
        tag: Some(Tag::new(new, stored.row_version)),
        identifier: Identifier {
            uid: new.to_string(),
        },
        representation: stored.record,
    }
    .answer(Prefer::of(headers)))
}

#[cfg(test)]
mod tests {
    use ferrotask_engine::execution::Loaded;
    use openehr_proc::draft::proc_2_0::definition::work_plan::WorkPlan;

    use super::usable;

    /// A one-task plan whose description names `state`.
    fn plan(state: &str) -> WorkPlan {
        serde_json::from_str(&format!(
            r#"{{"_type":"WORK_PLAN",
            "definition_id":{{"_type":"DEFINITION_ID","value":"org.example::openEHR-PROC-WORK_PLAN.ward_round.v1.0.0"}},
            "name":{{"_type":"DV_TEXT","value":"Ward round"}},
            "archetype_node_id":"id1",
            "original_language":{{"_type":"Terminology_code","terminology_id":"ISO_639-1","code_string":"en"}},
            "description":{{"_type":"RESOURCE_DESCRIPTION","original_author":{{"name":"FerroTASK test author"}},
                "lifecycle_state":"{state}",
                "details":[{{"_type":"RESOURCE_DESCRIPTION_ITEM","language":{{"_type":"Terminology_code","terminology_id":"ISO_639-1","code_string":"en"}},"purpose":"Synthetic test plan."}}]}},
            "subject_kind":"individual",
            "plans":[{{"_type":"TASK_PLAN","id":"p1","archetype_node_id":"id2",
                "name":{{"_type":"DV_TEXT","value":"plan"}},
                "body":{{"_type":"TASK_GROUP","id":"body","archetype_node_id":"id8",
                    "name":{{"_type":"DV_TEXT","value":"body"}},"required":true,
                    "ordering":"parallel","join":"all",
                    "members":[{{"_type":"PERFORMABLE_TASK","id":"t1","archetype_node_id":"id9",
                        "name":{{"_type":"DV_TEXT","value":"t1"}},"required":true}}]}}}}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn only_a_published_or_candidate_plan_is_usable() {
        assert_eq!(Loaded::Usable, usable(&plan("published")));
        assert_eq!(Loaded::Usable, usable(&plan("release_candidate")));
        for state in ["development", "deprecated", "rejected"] {
            assert_eq!(Loaded::NotUsable, usable(&plan(state)), "{state}");
        }
    }

    #[test]
    fn a_spelling_outside_the_five_states_is_not_usable() {
        for state in ["Published", "release-candidate", "unmanaged", ""] {
            assert_eq!(Loaded::NotUsable, usable(&plan(state)), "{state}");
        }
    }
}
