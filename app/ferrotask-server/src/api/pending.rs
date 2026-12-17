// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator's retry of a commit point in `commit pending`
//! (`docs/architecture.md` section 25.8).
//!
//! `POST /pending_commit/{commit_id}/retry` makes the point due now, so the
//! commit lane attempts it at once, reconciling it by its key first; the
//! point keeps its state until that attempt. It changes no composition and
//! decides nothing about the point, so it needs `admin-operator.u` and the
//! operator role and writes no journal entry. A held point is decided at
//! `POST /held_commit/{commit_id}/decision` ([`crate::api::halts`]). No
//! specification governs the binding: our own design.

use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ferrotask_store::commit::{self, CommitPointError, State};
use uuid::Uuid;

use crate::api::binding;
use crate::api::error::{ApiError, proc};
use crate::api::{Principal, Shared};

/// The refusal of a point that is not in `commit pending`.
const NOT_PENDING: &str = "the commit point is not in commit pending";

/// `POST /pending_commit/{commit_id}/retry`: makes a point in `commit
/// pending` due now, `204` with no body.
///
/// # Errors
///
/// [`proc::REQUEST`] for an id that is no UUID or a header naming a
/// committer, [`proc::NOT_FOUND`] for no such point, [`proc::STATE`] for a
/// point in any other state, and [`proc::UNAVAILABLE`] when the store
/// fails.
pub async fn retry(
    api: Shared,
    _principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let id = Uuid::try_parse(&text)
        .map_err(|_not_uuid| ApiError::new(proc::REQUEST, "the commit id is no UUID"))?;
    let pool = api.store.pool();
    let point = commit::point(pool, id).await.map_err(|error| match error {
        CommitPointError::Unknown => ApiError::new(proc::NOT_FOUND, "no commit point has that id"),
        error => ApiError::store(&error),
    })?;
    if point.state != State::CommitPending {
        return Err(ApiError::new(proc::STATE, NOT_PENDING));
    }
    // NOTE: docs/architecture.md section 25.8: a point the lane claimed and
    // committed meanwhile is no longer pending, so the retry is refused.
    if !commit::retry_now(pool, id)
        .await
        .map_err(|error| ApiError::store(&error))?
    {
        return Err(ApiError::new(proc::STATE, NOT_PENDING));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}
