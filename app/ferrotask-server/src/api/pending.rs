// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator's retry of a commit point in `commit pending`
//! (`docs/architecture.md` section 25.8).
//!
//! `POST /pending_commit/{commit_id}/retry` makes the point due now, so the
//! commit lane attempts it at once, reconciling it by its key first; the
//! point keeps its state until that attempt. It changes no composition and
//! decides nothing about the point, so it needs `admin-operator.u` and the
//! operator role; the journal names who retried it and when. A held point is decided at
//! `POST /held_commit/{commit_id}/decision` ([`crate::api::halts`]). No
//! specification governs the binding: our own design.

use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ferrotask_store::commit::CommitPointError;
use ferrotask_store::commit::retry::retry_now;
use ferrotask_store::journal::JournalError;

use crate::api::error::{ApiError, proc};
use crate::api::{Principal, Shared, halts};

/// `POST /pending_commit/{commit_id}/retry`: makes a point in `commit
/// pending` due now, `204` with no body.
///
/// # Errors
///
/// [`proc::REQUEST`] for an id that is no UUID or a header naming a
/// committer, [`proc::NOT_FOUND`] for no such point, [`proc::STATE`] for a
/// point in any other state, and [`proc::UNAVAILABLE`] in safe mode, while
/// the journal sink cannot be written, and when the store fails.
pub async fn retry(
    api: Shared,
    principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let id = halts::commit_id(&headers, &text)?;
    let mut tx = api
        .store
        .pool()
        .begin()
        .await
        .map_err(|error| ApiError::store(&error))?;
    retry_now(
        &mut tx,
        api.lane.signer(),
        api.lane.view(),
        (id, principal.person.subject()),
    )
    .await
    .map_err(refusal)?;
    tx.commit().await.map_err(|error| ApiError::store(&error))?;
    api.lane.committed();
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The refusal that answers a retry the store did not take.
fn refusal(refused: CommitPointError) -> ApiError {
    match refused {
        CommitPointError::Unknown => ApiError::new(proc::NOT_FOUND, "no commit point has that id"),
        pending @ CommitPointError::NotPending => ApiError::new(proc::STATE, pending.to_string()),
        CommitPointError::Journal(
            stopped @ (JournalError::SafeMode | JournalError::SinkUnavailable),
        ) => ApiError::new(proc::UNAVAILABLE, stopped.to_string()),
        error => ApiError::store(&error),
    }
}
