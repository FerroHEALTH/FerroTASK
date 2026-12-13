// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The runtime settings routes of `docs/architecture.md` sections 11.1 and
//! 25.11 on the ITS-REST binding, over [`SettingsService`].
//!
//! `GET /setting` lists every group and `GET /setting/{group}` reads one,
//! its settings version in its entity tag. A change is a `change_request`:
//! `POST /setting/{group}/change_request` proposes the group's new value
//! under `If-Match` on that version, `POST /change_request/{id}/decision`
//! approves or refuses it, and `DELETE /change_request/{id}` withdraws it.
//! A change in the safe direction takes effect at once. An invalid value is
//! refused with every failing field path and stores nothing, and a proposer
//! never approves their own change; the service checks who may take each
//! step and audits it. No specification governs the binding of the
//! settings: our own design.

use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ferrotask_store::settings::{self as stored, Row, State};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::api::binding::{self, Created, Page, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Principal, Shared};
use crate::settings::Group;
use crate::settings::service::{Committed, Refusal, SettingsService};

/// The refusal that answers a refused settings step.
fn refusal(refused: Refusal) -> ApiError {
    match refused {
        Refusal::Invalid(invalid) => {
            let mut error = ApiError::new(proc::PARAMETER, invalid.to_string());
            for field in &invalid.errors {
                error = error.detail(format!("{} {}", field.rule, field.path));
            }
            error
        }
        stale @ Refusal::Stale { .. } => ApiError::new(proc::STALE, stale.to_string()),
        forbidden @ Refusal::Forbidden(_) => ApiError::new(proc::FORBIDDEN, forbidden.to_string()),
        Refusal::NoProposal => ApiError::new(proc::NOT_FOUND, "no open change request has this id"),
        unavailable @ (Refusal::SafeMode | Refusal::SinkUnavailable | Refusal::Unseeded(_)) => {
            ApiError::new(proc::UNAVAILABLE, unavailable.to_string())
        }
        error => ApiError::store(&error),
    }
}

/// The settings service of this replica.
fn service(api: &Shared) -> Result<&SettingsService, ApiError> {
    Ok(&api.operations()?.settings)
}

/// The group a path names.
fn group(name: &str) -> Result<Group, ApiError> {
    Group::named(name)
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "no settings group has that name"))
}

/// A group's current value with its settings version.
#[derive(Debug, Serialize)]
struct Current {
    group: String,
    version: i64,
    schema_version: i32,
    value: Box<RawValue>,
}

impl Current {
    fn of(row: Row) -> Result<Self, ApiError> {
        Ok(Self {
            group: row.group,
            version: row.id,
            schema_version: row.schema_version,
            value: RawValue::from_string(row.value).map_err(|error| ApiError::store(&error))?,
        })
    }
}

/// `GET /setting`: every group's current value with its settings version,
/// paged by `offset` and `fetch`.
///
/// # Errors
///
/// [`proc::REQUEST`] for paging that does not read and
/// [`proc::UNAVAILABLE`] when the settings cannot be read.
pub async fn list(
    api: Shared,
    _principal: Principal,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let page = Page::of(query.as_deref())?;
    let groups = stored::current(api.store.pool())
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .map(Current::of)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(binding::read(&page.apply(groups), None))
}

/// The current row of `group`.
async fn current(api: &Shared, group: Group) -> Result<Row, ApiError> {
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    stored::current_in(&mut conn, group.name())
        .await
        .map_err(|error| ApiError::store(&error))?
        .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "the group is not seeded"))
}

/// `GET /setting/{group}`: one group's current value, its settings version
/// in its entity tag.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such group, and [`proc::UNAVAILABLE`] when
/// it cannot be read or is not seeded.
pub async fn get(
    api: Shared,
    _principal: Principal,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    let group = group(&name)?;
    let row = current(&api, group).await?;
    let tag = Tag::new(group.name(), row.id);
    Ok(binding::read(&Current::of(row)?, Some(&tag)))
}

/// A change request: an open proposal of a group's new value.
#[derive(Debug, Serialize)]
struct ChangeRequest {
    uid: i64,
    kind: &'static str,
    group: String,
    replaces: Option<i64>,
    proposer: String,
    value: Box<RawValue>,
}

impl ChangeRequest {
    fn of(row: Row) -> Result<Self, ApiError> {
        Ok(Self {
            uid: row.id,
            kind: "setting",
            group: row.group,
            replaces: row.replaces,
            proposer: row.proposer,
            value: RawValue::from_string(row.value).map_err(|error| ApiError::store(&error))?,
        })
    }
}

/// The entity tag of the open change request `id`.
fn open_tag(id: i64) -> Tag {
    Tag::new(id, "proposed")
}

/// The body of a created change request under `Prefer: return=identifier`.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: i64,
}

/// `POST /setting/{group}/change_request`: proposes a group's new value.
///
/// The body replaces the version `If-Match` names. A change in the safe
/// direction takes effect at once and answers `200` with the group's new
/// tag; any other is a change request waiting for its approver, answered
/// `201` with its `Location`.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no such group, [`proc::IF_MATCH`] without
/// `If-Match`, [`proc::STALE`] for another version, [`proc::PARAMETER`]
/// with every failing field path, [`proc::FORBIDDEN`] for a person who may
/// not propose the change, and [`proc::UNAVAILABLE`].
pub async fn propose(
    api: Shared,
    principal: Principal,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let group = group(&name)?;
    let row = current(&api, group).await?;
    Tag::new(group.name(), row.id).check(&headers)?;
    let json = std::str::from_utf8(&body)
        .map_err(|_not_text| ApiError::new(proc::REQUEST, "the value is no UTF-8 text"))?;
    let committed = service(&api)?
        .propose(&principal.person, group, row.id, json)
        .await
        .map_err(refusal)?;
    let Committed::Proposed { proposal } = committed else {
        let now = current(&api, group).await?;
        let tag = Tag::new(group.name(), now.id);
        return Ok(binding::read(&Current::of(now)?, Some(&tag)));
    };
    let request = pending(&api, proposal).await?;
    Ok(Created {
        location: format!("/change_request/{proposal}"),
        tag: Some(open_tag(proposal)),
        identifier: Identifier { uid: proposal },
        representation: request,
    }
    .answer(Prefer::of(&headers)))
}

/// The open change request `id`.
async fn pending(api: &Shared, id: i64) -> Result<ChangeRequest, ApiError> {
    let row = stored::pending(api.store.pool())
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .find(|row| row.id == id && row.state == State::Proposed)
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "no open change request has this id"))?;
    ChangeRequest::of(row)
}

/// `GET /change_request`: the change requests waiting for their approver,
/// oldest first, paged by `offset` and `fetch`.
///
/// # Errors
///
/// [`proc::REQUEST`] for paging that does not read and
/// [`proc::UNAVAILABLE`] when they cannot be read.
pub async fn requests(
    api: Shared,
    principal: Principal,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let page = Page::of(query.as_deref())?;
    let requests = stored::pending(api.store.pool())
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .filter(|row| row.state == State::Proposed)
        .map(|row| {
            ChangeRequest::of(row).and_then(|request| {
                serde_json::to_value(request).map_err(|error| ApiError::store(&error))
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    let mut requests = requests;
    for mapping in crate::api::user_mappings::pending(&api, &principal).await? {
        requests.push(serde_json::to_value(mapping).map_err(|error| ApiError::store(&error))?);
    }
    Ok(binding::read(&page.apply(requests), None))
}

/// The change request a path names: a setting's by its integer id, a user
/// mapping's by the mapping's UUID.
enum Named {
    Setting(i64),
    Mapping(uuid::Uuid),
}

/// The change request `text` names.
fn named(text: &str) -> Result<Named, ApiError> {
    match uuid::Uuid::try_parse(text) {
        Ok(mapping) => Ok(Named::Mapping(mapping)),
        Err(_not_uuid) => request_id(text).map(Named::Setting),
    }
}

/// The change request id a path names.
fn request_id(text: &str) -> Result<i64, ApiError> {
    text.parse().map_err(|_not_a_number| {
        ApiError::new(proc::REQUEST, "the change request id is no integer")
    })
}

/// `GET /change_request/{id}`: one open change request.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no open change request and
/// [`proc::UNAVAILABLE`].
pub async fn request(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let id = match named(&text)? {
        Named::Mapping(mapping) => {
            return crate::api::user_mappings::request(&api, &principal, mapping).await;
        }
        Named::Setting(id) => id,
    };
    let request = pending(&api, id).await?;
    Ok(binding::read(&request, Some(&open_tag(id))))
}

/// A decision on a change request.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    state: Decided,
}

/// The decided state.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Decided {
    Approved,
    Refused,
}

/// What a decision came to.
#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Outcome {
    Approved { version: i64 },
    Refused,
}

/// `POST /change_request/{id}/decision`: approves the open change request,
/// validated again against the settings current now, or refuses it, under
/// `If-Match` on its tag; its proposer never decides it.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no open change request, [`proc::IF_MATCH`] and
/// [`proc::STALE`], [`proc::FORBIDDEN`] for the proposer or a person
/// outside the change's approvers, [`proc::PARAMETER`] when the value no
/// longer validates, and [`proc::UNAVAILABLE`].
pub async fn decide(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let id = match named(&text)? {
        Named::Mapping(mapping) => {
            let decision: Decision = binding::json(&body)?;
            let approved = matches!(decision.state, Decided::Approved);
            return crate::api::user_mappings::decide(
                &api,
                &principal,
                mapping,
                (&headers, approved),
            )
            .await;
        }
        Named::Setting(id) => id,
    };
    pending(&api, id).await?;
    open_tag(id).check(&headers)?;
    let decision: Decision = binding::json(&body)?;
    let service = service(&api)?;
    let committed = match decision.state {
        Decided::Approved => service.approve(&principal.person, id).await,
        Decided::Refused => service.refuse(&principal.person, id).await,
    }
    .map_err(refusal)?;
    let outcome = match committed {
        Committed::Approved { version } => Outcome::Approved { version },
        _ => Outcome::Refused,
    };
    Ok((StatusCode::OK, axum::Json(outcome)).into_response())
}

/// `DELETE /change_request/{id}`: withdraws the open change request under
/// `If-Match` on its tag; only its proposer may.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no open change request, [`proc::IF_MATCH`] and
/// [`proc::STALE`], [`proc::FORBIDDEN`] for anyone but the proposer, and
/// [`proc::UNAVAILABLE`].
pub async fn withdraw(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let Named::Setting(id) = named(&text)? else {
        return Err(ApiError::new(
            proc::STATE,
            "a user mapping proposal is replaced by another, never withdrawn",
        ));
    };
    pending(&api, id).await?;
    open_tag(id).check(&headers)?;
    service(&api)?
        .withdraw(&principal.person, id)
        .await
        .map_err(refusal)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
