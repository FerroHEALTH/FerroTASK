// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The halt routes on the ITS-REST binding: the per-artefact and global
//! halts of a recall, the commit points a halt holds, and safe mode after a
//! restore (`docs/architecture.md` sections 25.1 and 25.10).
//!
//! A halt is the resource `/halt/global` or `/halt/{definition_id}`, set by
//! `POST /halt` and released by `DELETE`; its reason, and a release's, is
//! the `description.value` of `openehr-audit-details`, or the body's
//! `reason` on the `POST`. A held commit point is decided by `POST
//! /held_commit/{commit_id}/decision`, only once the halt that held it is
//! released, and safe mode is read and lifted at `/safe_mode`. Every step
//! goes through [`HaltService`] or [`crate::commit::HeldPoints`], which
//! audit it and take it with its signed journal entry; the guard admits
//! only a clinical approver or an administrator and each service checks
//! the role again. No specification governs the binding of a halt: our own
//! design.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ferrotask_store::commit;
use ferrotask_store::halt::Scope;
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::library;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::binding::{self, Created, Page, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Principal, Shared};
use crate::commit::{DecisionRefusal, Discarded};
use crate::halt::{HaltService, Refusal};

/// The id of the global halt.
const GLOBAL: &str = "global";

/// The refusal that answers a refused halt step.
fn refusal(refused: Refusal) -> ApiError {
    match refused {
        forbidden @ Refusal::Forbidden => ApiError::new(proc::FORBIDDEN, forbidden.to_string()),
        reason @ Refusal::NoReason => ApiError::new(proc::REQUEST, reason.to_string()),
        pending @ (Refusal::ReplayPending | Refusal::HeadsMissing | Refusal::EpochPending) => {
            ApiError::new(proc::STATE, pending.to_string())
        }
        unavailable @ (Refusal::SafeMode | Refusal::SinkUnavailable | Refusal::Unrecorded(_)) => {
            ApiError::new(proc::UNAVAILABLE, unavailable.to_string())
        }
        error => ApiError::store(&error),
    }
}

/// The refusal that answers a refused commit point decision.
fn decision_refusal(refused: DecisionRefusal) -> ApiError {
    match refused {
        forbidden @ DecisionRefusal::Forbidden => {
            ApiError::new(proc::FORBIDDEN, forbidden.to_string())
        }
        reason @ DecisionRefusal::NoReason => ApiError::new(proc::REQUEST, reason.to_string()),
        DecisionRefusal::Unknown => ApiError::new(proc::NOT_FOUND, "no commit point has that id"),
        refused @ (DecisionRefusal::NotHeld | DecisionRefusal::Halted) => {
            ApiError::new(proc::STATE, refused.to_string())
        }
        safe @ DecisionRefusal::SafeMode => ApiError::new(proc::UNAVAILABLE, safe.to_string()),
        DecisionRefusal::Cdr(error) => {
            tracing::warn!(error = %error, "the CDR could not be asked for a held point's key");
            ApiError::new(
                proc::CDR,
                "the CDR could not be asked for the commit point's key",
            )
        }
        error => ApiError::store(&error),
    }
}

/// The halt service of this replica.
fn service(api: &Shared) -> Result<&HaltService, ApiError> {
    Ok(&api.operations()?.halts)
}

/// The artefact a halt id names: `global`, or a loaded definition or
/// module by its complete identifier.
async fn scope(api: &Shared, id: &str) -> Result<Scope, ApiError> {
    if id == GLOBAL {
        return Ok(Scope::Global);
    }
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    for kind in [ArtefactKind::Tp, ArtefactKind::Cds] {
        if let Some(stored) = library::by_declared_id(&mut conn, kind, id)
            .await
            .map_err(|error| ApiError::store(&error))?
        {
            return Ok(Scope::Artefact(stored.content_hash));
        }
    }
    Err(ApiError::new(
        proc::NOT_FOUND,
        "no definition or module is loaded under the identifier",
    ))
}

/// The halts in force, by their ids.
async fn in_force(api: &Shared) -> Result<InForce, ApiError> {
    let halts = service(api)?.in_force().await.map_err(refusal)?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let mut ids = Vec::with_capacity(halts.artefacts.len());
    for hash in &halts.artefacts {
        let stored = library::read(&mut conn, hash)
            .await
            .map_err(|error| ApiError::store(&error))?
            .ok_or_else(|| ApiError::new(proc::UNAVAILABLE, "a halted artefact is not stored"))?;
        ids.push(stored.declared_id);
    }
    Ok(InForce {
        global: halts.global,
        safe_mode: halts.safe_mode,
        artefacts: ids,
    })
}

/// The halts in force.
#[derive(Debug, Serialize)]
struct InForce {
    global: bool,
    safe_mode: bool,
    artefacts: Vec<String>,
}

impl InForce {
    fn holds(&self, id: &str) -> bool {
        if id == GLOBAL {
            self.global
        } else {
            self.artefacts.iter().any(|artefact| artefact == id)
        }
    }
}

/// One halt in force.
#[derive(Debug, Serialize)]
struct Halt<'a> {
    uid: &'a str,
}

/// The entity tag of the halt `id` in force.
fn halt_tag(id: &str) -> Tag {
    Tag::new(id, "on")
}

/// `GET /halt`: the global switch, safe mode and every halted artefact by
/// its identifier.
///
/// # Errors
///
/// [`proc::UNAVAILABLE`] when the halts cannot be read.
pub async fn list(api: Shared, _principal: Principal) -> Result<Response, ApiError> {
    Ok(binding::read(&in_force(&api).await?, None))
}

/// `GET /halt/{id}`: the halt `id` while it is in force.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for a halt not in force and [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    _principal: Principal,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    if !in_force(&api).await?.holds(&id) {
        return Err(ApiError::new(proc::NOT_FOUND, "no such halt is in force"));
    }
    Ok(binding::read(&Halt { uid: &id }, Some(&halt_tag(&id))))
}

/// A halt to set: the artefact it names, none for the global halt, and why.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetHalt {
    definition: Option<String>,
    reason: String,
}

/// `POST /halt`: sets the halt the body names, `201` with its `Location`.
///
/// # Errors
///
/// [`proc::REQUEST`] for a body that does not read or names no reason,
/// [`proc::NOT_FOUND`] for no such artefact, [`proc::FORBIDDEN`] for
/// another role, and [`proc::UNAVAILABLE`].
pub async fn halt(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let set: SetHalt = binding::json(&body)?;
    let id = set.definition.unwrap_or_else(|| GLOBAL.to_owned());
    let scope = scope(&api, &id).await?;
    service(&api)?
        .halt(&principal.person, scope, &set.reason)
        .await
        .map_err(refusal)?;
    Ok(Created {
        location: format!("/halt/{id}"),
        tag: Some(halt_tag(&id)),
        identifier: Halt { uid: &id },
        representation: Halt { uid: &id },
    }
    .answer(Prefer::of(&headers)))
}

/// `DELETE /halt/{id}`: releases the halt under `If-Match`, its reason the
/// `openehr-audit-details` description; the held commit points stay held
/// until decided.
///
/// # Errors
///
/// As [`halt`], [`proc::IF_MATCH`] and [`proc::STALE`], and
/// [`proc::UNAVAILABLE`] in safe mode or a sink outage, which take no
/// release.
pub async fn release(
    api: Shared,
    principal: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let reason = binding::audit_description(&headers)?;
    if !in_force(&api).await?.holds(&id) {
        return Err(ApiError::new(proc::NOT_FOUND, "no such halt is in force"));
    }
    halt_tag(&id).check(&headers)?;
    let scope = scope(&api, &id).await?;
    service(&api)?
        .release(&principal.person, scope, &reason)
        .await
        .map_err(refusal)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Safe mode as the store holds it.
#[derive(Debug, Serialize)]
struct SafeMode {
    safe_mode: bool,
}

/// The entity tag of safe mode in `on`.
fn safe_tag(on: bool) -> Tag {
    Tag::new("safe_mode", if on { "on" } else { "off" })
}

/// `GET /safe_mode`: whether the store is in safe mode.
///
/// # Errors
///
/// [`proc::UNAVAILABLE`] when it cannot be read.
pub async fn safe_mode(api: Shared, _principal: Principal) -> Result<Response, ApiError> {
    let on = service(&api)?.in_force().await.map_err(refusal)?.safe_mode;
    Ok(binding::read(
        &SafeMode { safe_mode: on },
        Some(&safe_tag(on)),
    ))
}

/// `DELETE /safe_mode`: lifts safe mode under `If-Match` once its journal
/// replay is complete.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] when the store is not in safe mode,
/// [`proc::IF_MATCH`] and [`proc::STALE`], [`proc::FORBIDDEN`] for another
/// role, [`proc::STATE`] while the replay, the chain heads or the restore
/// epoch are pending, and [`proc::UNAVAILABLE`].
pub async fn lift(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let service = service(&api)?;
    if !service.in_force().await.map_err(refusal)?.safe_mode {
        return Err(ApiError::new(
            proc::NOT_FOUND,
            "the store is not in safe mode",
        ));
    }
    safe_tag(true).check(&headers)?;
    service
        .lift_safe_mode(&principal.person)
        .await
        .map_err(refusal)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// A held commit point as the operator sees it: no EHR id and no
/// composition.
#[derive(Debug, Serialize)]
struct Held {
    commit_id: Uuid,
    artefact: String,
    template_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cdr_status: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refusal_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
}

/// `GET /held_commit`: every commit point a halt holds, paged by `offset`
/// and `fetch`.
///
/// # Errors
///
/// [`proc::REQUEST`] for paging that does not read and
/// [`proc::UNAVAILABLE`] when the points cannot be read.
pub async fn held(
    api: Shared,
    _principal: Principal,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let page = Page::of(query.as_deref())?;
    let points: Vec<Held> = commit::held::points(api.store.pool(), page.window())
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .map(|point| Held {
            commit_id: point.commit_id,
            artefact: hex::encode(point.artefact_hash),
            template_id: point.template_id,
            cdr_status: point.cdr_status,
            refusal_class: point.refusal_class,
            request_id: point.request_id,
        })
        .collect();
    Ok(binding::read(&points, None))
}

/// A decision on a held commit point.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PointDecision {
    outcome: PointOutcome,
    reason: String,
}

/// What a held point is decided to.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PointOutcome {
    Release,
    Discard,
}

/// What a decision on a held point came to.
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum Decided {
    Released,
    Discarded,
    Committed,
}

/// `POST /held_commit/{commit_id}/decision`: releases or discards a point.
///
/// A released point is committed by the commit lane after reconciling it by
/// its key; a discard asks the CDR for the key first, and a point the CDR
/// holds is recorded as committed instead.
///
/// # Errors
///
/// [`proc::REQUEST`] for an id that is no UUID or a body that does not
/// read, [`proc::FORBIDDEN`] for another role, [`proc::NOT_FOUND`] for no
/// such point, [`proc::STATE`] for a point not held or still halted,
/// [`proc::CDR`] when the CDR cannot be asked, and [`proc::UNAVAILABLE`].
pub async fn decide(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let id = Uuid::try_parse(&text)
        .map_err(|_not_uuid| ApiError::new(proc::REQUEST, "the commit id is no UUID"))?;
    let decision: PointDecision = binding::json(&body)?;
    let points = &api.operations()?.held;
    let decided = match decision.outcome {
        PointOutcome::Release => points
            .release(&principal.person, id, &decision.reason)
            .await
            .map(|_seq| Decided::Released),
        PointOutcome::Discard => points
            .discard(&principal.person, id, &decision.reason)
            .await
            .map(|discarded| match discarded {
                Discarded::Discarded(_seq) => Decided::Discarded,
                Discarded::Committed(_version) => Decided::Committed,
            }),
    }
    .map_err(decision_refusal)?;
    Ok(Json(decided).into_response())
}
