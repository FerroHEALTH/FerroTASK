// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! `POST /change_set` and `GET /change_set/{uid}` on the ITS-REST binding.
//!
//! A `CHANGE_SET` carries `create_execution` for several subjects,
//! `bulk_transition` and `bulk_assign`: every member is applied or none,
//! and the set is kept as a record (PROC 2.0.0 draft, "REST binding
//! (ITS)", rule R4; "Worklist operations", rule W3). A member's `change` is
//! an `UPDATE_TASK_TRANSITION`, an `UPDATE_ALLOCATION` or a
//! `CREATE_WORK_PLAN_EXECUTION` named by its `_type`; a transition or an
//! allocation names its `target` and the entity tag it read as
//! `preceding_version` (`Inv_target_by_change`) and reaches a coordination
//! task only. A read answers the members whose EHR the caller reads.

use std::collections::BTreeSet;

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::HeaderMap;
use axum::response::Response;
use ferrohealth_smart::openehr::smart_scopes::Permission;
use ferrotask_engine::allocation::{Caller, Operation, Rights as AllocationRights};
use ferrotask_engine::bulk::{BulkRefusal, Member};
use ferrotask_engine::perform::Rights;
use ferrotask_store::bulk::MemberError;
use ferrotask_store::change_set::{self, Applying, Change, ChangeSetError, Header};
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::execution::task_execution::TaskExecution;
use openehr_proc::draft::proc_2_0::history::allocation_kind::AllocationKind;
use openehr_rm::v1_2::common::generic::party_proxy::PartyProxy;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::api::binding::{self, Created, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::executions::{Create, Prepared, caller, prepare_member};
use crate::api::task_ops::{UpdateAllocation, allocation_refused, matches};
use crate::api::tasks::UpdateTaskTransition;
use crate::api::{Api, DATA_CATEGORY, Principal, Shared, executor_error, not_found, uid};
use crate::settings::rights::Role;
use crate::smart::table::Family;

/// A `CHANGE_SET` as a client posts it: the members, and none of the
/// attributes the service assigns.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeSetIn {
    /// The changes, applied in order.
    pub members: Vec<MemberIn>,
}

/// A `CHANGE_SET_MEMBER` as a client posts it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberIn {
    /// The task the change applies to; absent for a creation.
    pub target: Option<HierObjectId>,
    /// The target's entity tag, as `If-Match` would carry it.
    pub preceding_version: Option<String>,
    /// The change, named by its `_type`.
    pub change: Box<RawValue>,
}

/// The change of a member, by its `_type`.
#[derive(Debug, Deserialize)]
#[serde(tag = "_type")]
enum ChangeIn {
    #[serde(rename = "UPDATE_TASK_TRANSITION")]
    Transition(Box<UpdateTaskTransition>),
    #[serde(rename = "UPDATE_ALLOCATION")]
    Allocation(Box<UpdateAllocation>),
    #[serde(rename = "CREATE_WORK_PLAN_EXECUTION")]
    Create(Box<Create>),
}

/// A `CHANGE_SET_MEMBER` as kept and answered.
#[derive(Debug, Serialize, Deserialize)]
struct MemberRecord {
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<HierObjectId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preceding_version: Option<String>,
    change: Box<RawValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<HierObjectId>,
}

/// A `CHANGE_SET` as answered.
#[derive(Debug, Serialize)]
struct ChangeSetOut {
    uid: HierObjectId,
    members: Vec<MemberRecord>,
    actor: PartyProxy,
    time: Iso8601DateTime,
}

/// One member read and checked, ready to apply.
enum Ready {
    Transition {
        target: Member<Uuid>,
        key: Option<ferrotask_store::seal::SubjectKey>,
        body: Box<UpdateTaskTransition>,
    },
    Allocation {
        target: Member<Uuid>,
        key: Option<ferrotask_store::seal::SubjectKey>,
        body: Box<UpdateAllocation>,
    },
    Create(Box<Prepared>),
}

/// The task and row version `target` and `preceding_version` name.
fn targeted(
    index: usize,
    target: Option<&HierObjectId>,
    tag: Option<&str>,
) -> Result<Member<Uuid>, ApiError> {
    let refused = |message: &str| {
        ApiError::new(proc::PARAMETER, message.to_owned()).detail(format!("/members/{index}"))
    };
    let (Some(target), Some(tag)) = (target, tag) else {
        return Err(refused(
            "a transition or allocation names target and preceding_version (Inv_target_by_change)",
        ));
    };
    let task = uid(target.value())?;
    let tag = tag.trim_matches('"');
    let (named, version) = tag
        .split_once("::")
        .ok_or_else(|| refused("preceding_version is no entity tag of the target"))?;
    if named != task.to_string() {
        return Err(refused("preceding_version is no entity tag of the target"));
    }
    let preceding_version = version
        .parse()
        .map_err(|_not_a_version| refused("preceding_version is no entity tag of the target"))?;
    Ok(Member {
        task,
        preceding_version,
    })
}

/// Reads and checks the member `index`.
async fn ready(
    api: &Api,
    principal: &Principal,
    index: usize,
    member: &MemberIn,
) -> Result<Ready, ApiError> {
    let change: ChangeIn = serde_json::from_str(member.change.get()).map_err(|error| {
        ApiError::new(proc::REQUEST, error.to_string()).detail(format!("/members/{index}/change"))
    })?;
    if let ChangeIn::Create(body) = change {
        if member.target.is_some() || member.preceding_version.is_some() {
            return Err(ApiError::new(
                proc::PARAMETER,
                "a creation names no target (Inv_target_by_change)",
            )
            .detail(format!("/members/{index}")));
        }
        return Ok(Ready::Create(Box::new(
            prepare_member(api, principal, *body).await?,
        )));
    }
    let target = targeted(
        index,
        member.target.as_ref(),
        member.preceding_version.as_deref(),
    )?;
    let (read, key) = api.task(principal, target.task).await?;
    let ehr = read
        .task
        .ehr_id
        .as_ref()
        .or(read.work_plan.ehr_id.as_ref())
        .map(HierObjectId::value);
    principal.covers(
        Family::Task,
        Permission::Update,
        &read.work_plan.definition.value,
        ehr,
    )?;
    match change {
        ChangeIn::Transition(body) => {
            if body.composition.is_some() || !body.entries.is_empty() {
                return Err(ApiError::new(
                    proc::COORDINATION,
                    "a change set's transition commits nothing",
                )
                .detail(format!("/members/{index}/change")));
            }
            Ok(Ready::Transition { target, key, body })
        }
        ChangeIn::Allocation(body) => {
            let assigning = matches!(
                body.kind,
                AllocationKind::Assigned | AllocationKind::Reassigned
            );
            if assigning != body.owner.is_some() {
                return Err(ApiError::new(
                    proc::REQUEST,
                    "an owner is named exactly for assigned and reassigned (Inv_owner_by_kind)",
                )
                .detail(format!("/members/{index}/change")));
            }
            Ok(Ready::Allocation { target, key, body })
        }
        ChangeIn::Create(_) => Err(not_found()),
    }
}

/// The refusal of a change set, naming the member it stopped at.
fn refused(error: ChangeSetError) -> ApiError {
    match error {
        ChangeSetError::List(refusal @ BulkRefusal::Twice(_)) => {
            ApiError::new(proc::PARAMETER, refusal.to_string())
        }
        ChangeSetError::List(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
        ChangeSetError::Member { index, cause } => {
            let refusal = match *cause {
                MemberError::Refused(refusal) => {
                    ApiError::new(proc::COORDINATION, refusal.to_string())
                }
                MemberError::Transition(error) => executor_error(error),
                MemberError::Allocation(error) => allocation_refused(error),
                error => ApiError::store(&error),
            };
            refusal.detail(format!("/members/{index}"))
        }
        error => ApiError::store(&error),
    }
}

/// The allocation an `UPDATE_ALLOCATION` asks for.
fn operation(
    body: &UpdateAllocation,
    mine: &[openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText],
    spec: Option<&PerformerSpec>,
) -> Operation {
    match (&body.kind, &body.owner) {
        (AllocationKind::Claimed, _) => Operation::Claim(matches(spec, mine)),
        (AllocationKind::Assigned, Some(party)) => Operation::Assign {
            matches: matches(spec, &body.roles),
            party: party.clone(),
        },
        (AllocationKind::Reassigned, Some(party)) => Operation::Reassign {
            matches: matches(spec, &body.roles),
            party: party.clone(),
        },
        _ => Operation::Release,
    }
}

/// The allocation a member chooses for the task it reaches.
type Chooser = Box<dyn Fn(&TaskExecution, Option<&PerformerSpec>) -> Operation + Send + Sync>;

/// The chooser of the allocation `body` asks for, the caller holding `mine`.
fn chooser(
    body: &UpdateAllocation,
    mine: &[openehr_rm::v1_2::data_types::text::dv_coded_text::DvCodedText],
) -> Chooser {
    let body = UpdateAllocation {
        kind: body.kind.clone(),
        owner: body.owner.clone(),
        roles: body.roles.clone(),
    };
    let mine = mine.to_vec();
    Box::new(move |_, spec| operation(&body, &mine, spec))
}

/// The members of the store's change set, each borrowing what was read
/// for it.
fn applying<'a>(
    readied: &'a [Ready],
    records: &'a [String],
    creations: &'a [Option<ferrotask_engine::phase::Create<'a>>],
    choosers: &'a [Option<Chooser>],
    rights: Rights,
) -> Result<Vec<Applying<'a>>, ApiError> {
    let mut members = Vec::with_capacity(readied.len());
    for (index, ready) in readied.iter().enumerate() {
        let record = records.get(index).map_or("", String::as_str);
        let member = match ready {
            Ready::Transition { target, key, body } => Applying {
                target: Some(*target),
                change: Change::Transition {
                    verb: &body.transition,
                    rights,
                    reason: body.reason.as_ref(),
                    comment: body.comment.as_deref(),
                },
                subject: key.as_ref(),
                record,
            },
            Ready::Allocation { target, key, .. } => Applying {
                target: Some(*target),
                change: Change::Allocation(
                    choosers
                        .get(index)
                        .and_then(Option::as_deref)
                        .ok_or_else(not_found)?,
                ),
                subject: key.as_ref(),
                record,
            },
            Ready::Create(prepared) => Applying {
                target: None,
                change: Change::Create(
                    creations
                        .get(index)
                        .and_then(Option::as_ref)
                        .ok_or_else(not_found)?,
                ),
                subject: prepared.key.as_ref(),
                record,
            },
        };
        members.push(member);
    }
    Ok(members)
}

/// `POST /change_set`: applies the `CHANGE_SET` all or none and answers
/// it kept at `/change_set/{uid}`.
///
/// # Errors
///
/// [`proc::REQUEST`] for a body that does not read, [`proc::NOT_FOUND`]
/// for a target the caller may not read, [`proc::PARAMETER`] for no
/// member, a task named twice or a member that breaks
/// `Inv_target_by_change`, [`proc::COORDINATION`] for a member that is no
/// coordination task, [`proc::STALE`] for a stale `preceding_version`, the
/// refusal of the member's own operation naming its position in
/// `validationErrors`, [`proc::CDR`] and [`proc::UNAVAILABLE`]; nothing is
/// then applied.
pub async fn post(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let set: ChangeSetIn = binding::json(&body)?;
    let mut readied = Vec::with_capacity(set.members.len());
    for (index, member) in set.members.iter().enumerate() {
        readied.push(ready(&api, &principal, index, member).await?);
    }
    let records: Vec<String> = set
        .members
        .iter()
        .map(|member| {
            serde_json::to_string(&MemberRecord {
                target: member.target.clone(),
                preceding_version: member.preceding_version.clone(),
                change: member.change.clone(),
                result: None,
            })
            .map_err(|error| ApiError::store(&error))
        })
        .collect::<Result<_, _>>()?;
    let at = api.now().await?;
    let now = at
        .value
        .parse::<jiff::Timestamp>()
        .map_err(|error| ApiError::store(&error))?
        .to_zoned_datetime(jiff::tz::TimeZone::UTC);
    let who = caller(&principal);
    let assigner = principal.person.holds(Role::Assigner);
    let allocator = Caller::Person {
        party: principal.actor.clone(),
        rights: AllocationRights {
            assign: assigner,
            reassign: assigner,
        },
    };
    let rights = Rights {
        reassign: assigner,
        correct_records: principal.person.holds(Role::RecordCorrector),
    };
    let creations: Vec<Option<ferrotask_engine::phase::Create<'_>>> = readied
        .iter()
        .map(|ready| match ready {
            Ready::Create(prepared) => Some(prepared.creating(ferrotask_engine::execution::Act {
                caller: &who,
                at: &at,
                reason: None,
            })),
            _ => None,
        })
        .collect();
    let mine = principal.roles.clone();
    let choosers: Vec<Option<Chooser>> = readied
        .iter()
        .map(|ready| match ready {
            Ready::Allocation { body, .. } => Some(chooser(body, &mine)),
            _ => None,
        })
        .collect();
    let members = applying(&readied, &records, &creations, &choosers, rights)?;
    let set_id = Uuid::new_v4();
    change_set::apply(
        api.store.pool(),
        api.service.cdr(),
        Header {
            uid: set_id,
            actor: &principal.actor,
            caller: &who,
            allocator: &allocator,
            at: &at,
            now: &now,
            data_category: DATA_CATEGORY,
            service: Some(api.service.client_id()),
        },
        &members,
    )
    .await
    .map_err(refused)?;
    let read = read_set(&api, &principal, set_id).await?;
    Ok(Created {
        location: format!("/change_set/{set_id}"),
        tag: Some(Tag::new(set_id, 0)),
        identifier: Identifier {
            uid: set_id.to_string(),
        },
        representation: read,
    }
    .answer(Prefer::of(&headers)))
}

/// The body of a created change set under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: String,
}

/// The change set `set_id` with the members the caller may read.
async fn read_set(
    api: &Api,
    principal: &Principal,
    set_id: Uuid,
) -> Result<ChangeSetOut, ApiError> {
    let key_ids: BTreeSet<Uuid> = change_set::sealing_keys(api.store.pool(), set_id)
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .collect();
    let keys = api.readable_keys(principal, key_ids).await?;
    let stored = change_set::read(api.store.pool(), set_id, &keys)
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(not_found)?;
    let members = stored
        .members
        .into_iter()
        .map(|(record, result)| {
            let mut member: MemberRecord =
                serde_json::from_str(&record).map_err(|error| ApiError::store(&error))?;
            member.result = Some(HierObjectId::new(result).map_err(|_not_an_id| {
                ApiError::new(
                    proc::UNAVAILABLE,
                    "a change set's result is no HIER_OBJECT_ID",
                )
            })?);
            Ok(member)
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    // NOTE: PROC 2.0.0 draft, "REST binding (ITS)", rule R14: a change set none of whose members the caller may read is answered as unknown.
    if members.is_empty() {
        return Err(not_found());
    }
    Ok(ChangeSetOut {
        uid: HierObjectId::from(set_id),
        members,
        actor: stored.actor,
        time: Iso8601DateTime { value: stored.time },
    })
}

/// `GET /change_set/{uid}`: the change set with the members whose EHR the
/// caller reads.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such change set, [`proc::CDR`] and
/// [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let set_id = uid(&text)?;
    let read = read_set(&api, &principal, set_id).await?;
    Ok(binding::read(&read, Some(&Tag::new(set_id, 0))))
}
