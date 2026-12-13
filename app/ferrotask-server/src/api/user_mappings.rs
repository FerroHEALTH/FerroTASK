// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The user mapping routes (`docs/architecture.md` section 11.3), over
//! [`UserMappings`](crate::user_mapping::UserMappings).
//!
//! `GET /user_mapping` lists the newest row of every mapping. A change is a
//! change request of the kind `user_mapping`, beside the settings' own:
//! `POST /user_mapping/change_request` proposes it, and it is read, listed
//! and approved through `/change_request/{uid}`, its `uid` the mapping's
//! UUID where a setting's is an integer. A second administrator approves
//! it; a proposal is never refused or withdrawn, a later proposal replaces
//! it. No specification governs the binding of user mappings: our own
//! design.

use axum::body::Bytes;
use axum::response::{IntoResponse, Response};
use ferrotask_store::user_mapping::{Row, State};
use http::{HeaderMap, Method, StatusCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::binding::{self, Created, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Api, Principal, Routes, Shared};
use crate::user_mapping::Refusal;

/// The kind of a user mapping change request.
pub const KIND: &str = "user_mapping";

/// One mapping row, as the routes answer it.
#[derive(Debug, Serialize)]
pub(crate) struct Mapping {
    uid: Uuid,
    kind: &'static str,
    version: i32,
    client_iss: String,
    user_id: String,
    cdr_subject: String,
    state: &'static str,
    set_by: String,
}

impl From<Row> for Mapping {
    fn from(row: Row) -> Self {
        Self {
            uid: row.mapping_id,
            kind: KIND,
            version: row.version,
            client_iss: row.client_iss,
            user_id: row.user_id,
            cdr_subject: row.cdr_subject,
            state: match row.state {
                State::Proposed => "proposed",
                State::Approved => "approved",
                State::Retired => "retired",
            },
            set_by: row.set_by,
        }
    }
}

/// The body of a proposal.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    #[serde(default)]
    uid: Option<Uuid>,
    client_iss: String,
    user_id: String,
    cdr_subject: String,
}

/// The identifier body of a created change request.
#[derive(Debug, Serialize)]
struct Identifier {
    uid: Uuid,
}

/// `GET /user_mapping`: the newest row of every mapping.
///
/// # Errors
///
/// [`proc::FORBIDDEN`] for a person who is no administrator and
/// [`proc::UNAVAILABLE`].
pub async fn list(api: Shared, principal: Principal) -> Result<Response, ApiError> {
    let rows = mappings(&api)?
        .list(&principal.person)
        .await
        .map_err(|refused| refusal(&refused))?;
    let rows: Vec<Mapping> = rows.into_iter().map(Mapping::from).collect();
    Ok(binding::read(&rows, None))
}

/// `POST /user_mapping/change_request`: proposes a mapping, a new one or,
/// with `uid`, a change of that mapping; answered `201` with its
/// `Location` under `/change_request`.
///
/// # Errors
///
/// [`proc::REQUEST`] for a body that does not read, [`proc::FORBIDDEN`]
/// for a person who is no administrator, [`proc::PARAMETER`] for an empty
/// field, [`proc::NOT_FOUND`], [`proc::STATE`] for a conflict and
/// [`proc::UNAVAILABLE`].
pub async fn propose(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let body: Proposal = binding::json(&body)?;
    let row = mappings(&api)?
        .propose(
            &principal.person,
            body.uid,
            &body.client_iss,
            &body.user_id,
            &body.cdr_subject,
        )
        .await
        .map_err(|refused| refusal(&refused))?;
    let uid = row.mapping_id;
    Ok(Created {
        location: format!("/change_request/{uid}"),
        tag: Some(Tag::new(uid, PROPOSED)),
        identifier: Identifier { uid },
        representation: Mapping::from(row),
    }
    .answer(Prefer::of(&headers)))
}

/// The open user mapping change requests `principal` may see: none for a
/// person who is no administrator.
pub(crate) async fn pending(api: &Api, principal: &Principal) -> Result<Vec<Mapping>, ApiError> {
    match mappings(api)?.list(&principal.person).await {
        Ok(rows) => Ok(rows
            .into_iter()
            .filter(|row| row.state == State::Proposed)
            .map(Mapping::from)
            .collect()),
        Err(Refusal::Forbidden) => Ok(Vec::new()),
        Err(other) => Err(refusal(&other)),
    }
}

/// `GET /change_request/{uid}` of a user mapping: its open proposal.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no open proposal and the errors of
/// [`pending`].
pub(crate) async fn request(
    api: &Api,
    principal: &Principal,
    uid: Uuid,
) -> Result<Response, ApiError> {
    let open = open(api, principal, uid).await?;
    Ok(binding::read(&open, Some(&Tag::new(uid, PROPOSED))))
}

/// `POST /change_request/{uid}/decision` of a user mapping: a second
/// administrator approves its open proposal, under `If-Match` on its tag.
///
/// # Errors
///
/// [`proc::NOT_FOUND`] for no open proposal, [`proc::IF_MATCH`] and
/// [`proc::STALE`], [`proc::STATE`] for a refusal, which a proposal has
/// none of, [`proc::FORBIDDEN`] for the proposer or a person who is no
/// administrator, and [`proc::UNAVAILABLE`].
pub(crate) async fn decide(
    api: &Api,
    principal: &Principal,
    uid: Uuid,
    (headers, approved): (&HeaderMap, bool),
) -> Result<Response, ApiError> {
    open(api, principal, uid).await?;
    Tag::new(uid, PROPOSED).check(headers)?;
    if !approved {
        return Err(ApiError::new(
            proc::STATE,
            "a user mapping proposal is replaced by another, never refused",
        ));
    }
    let row = mappings(api)?
        .approve(&principal.person, uid)
        .await
        .map_err(|refused| refusal(&refused))?;
    Ok((StatusCode::OK, axum::Json(Mapping::from(row))).into_response())
}

/// The open proposal of the mapping `uid`.
async fn open(api: &Api, principal: &Principal, uid: Uuid) -> Result<Mapping, ApiError> {
    pending(api, principal)
        .await?
        .into_iter()
        .find(|mapping| mapping.uid == uid)
        .ok_or_else(|| ApiError::new(proc::NOT_FOUND, "no open change request has this id"))
}

/// The version part of an open proposal's entity tag.
const PROPOSED: &str = "proposed";

/// The mapping service.
fn mappings(api: &Api) -> Result<&crate::user_mapping::UserMappings, ApiError> {
    Ok(&api.operations()?.mappings)
}

/// The refusal that answers a mapping step's refusal.
fn refusal(refused: &Refusal) -> ApiError {
    let message = refused.to_string();
    match refused {
        Refusal::Forbidden | Refusal::OwnProposal => ApiError::new(proc::FORBIDDEN, message),
        Refusal::Incomplete => ApiError::new(proc::PARAMETER, message),
        Refusal::Unknown => ApiError::new(proc::NOT_FOUND, message),
        Refusal::Conflict(_) => ApiError::new(proc::STATE, message),
        Refusal::Unavailable(_) | Refusal::Store(_) => ApiError::new(proc::UNAVAILABLE, message),
    }
}

impl Routes {
    /// The user mapping routes.
    pub(super) fn user_mappings(self) -> Self {
        self.route(&Method::GET, "/user_mapping", "list_user_mappings", list)
            .route(
                &Method::POST,
                "/user_mapping/change_request",
                "propose_user_mapping",
                propose,
            )
    }
}
