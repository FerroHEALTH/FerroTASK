// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The commit points that wait in `commit pending` or `held`, as an
//! operator lists them (`docs/architecture.md` sections 12, 25.8 and
//! 25.10).
//!
//! A listed point names what its last attempt brought back, the CDR's
//! status, the typed refusal class and the request id, and never the EHR,
//! the composition or a CDR error body, which the store never holds
//! (section 9.1). No specification governs the listing: our own design.

use ferrotask_operator_api::governance::WaitingState;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{CommitPointError, State};
use crate::page::Window;

/// A waiting point as an operator sees it: no EHR id and no composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingPoint {
    /// The point's id.
    pub commit_id: Uuid,
    /// The execution it came from, when a plan made it.
    pub execution: Option<Uuid>,
    /// The decision record it came from, when an evaluation made it.
    pub decision: Option<Uuid>,
    /// The state it waits in.
    pub state: WaitingState,
    /// The content hash of the artefact that generated it.
    pub artefact_hash: Vec<u8>,
    /// The template its composition is of.
    pub template_id: String,
    /// The attempts that reached an outcome.
    pub attempts: i32,
    /// The CDR's status on its last attempt, if any.
    pub cdr_status: Option<i16>,
    /// The refusal class of that attempt, if any.
    pub refusal_class: Option<String>,
    /// The request id that attempt sent, if any.
    pub request_id: Option<String>,
    /// For a point in `commit pending`, the instant of its next attempt,
    /// RFC 3339 in UTC with microseconds.
    pub next_attempt: Option<String>,
}

/// The stored name of `state`.
const fn stored(state: WaitingState) -> &'static str {
    match state {
        WaitingState::CommitPending => State::CommitPending.as_str(),
        WaitingState::Held => State::Held.as_str(),
    }
}

/// Returns the commit keys of the points of `execution` that are held or in
/// `commit pending`, in key order.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the read fails.
pub async fn keys(
    conn: &mut PgConnection,
    execution: Uuid,
) -> Result<Vec<String>, CommitPointError> {
    Ok(sqlx::query_scalar(
        "SELECT commit_key FROM commit_point WHERE execution_id = $1 \
         AND commit_state IN ('held', 'commit pending') ORDER BY commit_key",
    )
    .bind(execution)
    .fetch_all(conn)
    .await?)
}

/// Returns the points in any of `states` that `window` selects, by state
/// in the order of [`WaitingState::ALL`] and then by id.
///
/// # Errors
///
/// Returns [`CommitPointError::Store`] when the read fails, and
/// [`CommitPointError::UnknownState`] for a row in a state not asked for.
pub async fn points(
    pool: &PgPool,
    states: &[WaitingState],
    window: Window,
) -> Result<Vec<WaitingPoint>, CommitPointError> {
    type Row = (
        Uuid,
        Option<Uuid>,
        Option<Uuid>,
        String,
        Vec<u8>,
        String,
        i32,
        Option<i16>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let names: Vec<&str> = states.iter().map(|state| stored(*state)).collect();
    let rows: Vec<Row> = window
        .bind(
            sqlx::query_as(
                "SELECT commit_id, execution_id, decision_uid, commit_state, artefact_hash, template_id, \
                 attempts, cdr_status, refusal_class, request_id, \
                 CASE WHEN commit_state = 'commit pending' THEN \
                 to_char(next_attempt_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') END \
                 FROM commit_point WHERE commit_state = ANY($3) \
                 ORDER BY commit_state = 'held', commit_id OFFSET $1 LIMIT $2",
            ),
        )
        .bind(names)
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(
            |(
                commit_id,
                execution,
                decision,
                state,
                artefact_hash,
                template_id,
                attempts,
                cdr_status,
                refusal_class,
                request_id,
                next_attempt,
            )| {
                let state = WaitingState::ALL
                    .into_iter()
                    .find(|waiting| stored(*waiting) == state)
                    .ok_or(CommitPointError::UnknownState)?;
                Ok(WaitingPoint {
                    commit_id,
                    execution,
                    decision,
                    state,
                    artefact_hash,
                    template_id,
                    attempts,
                    cdr_status,
                    refusal_class,
                    request_id,
                    next_attempt,
                })
            },
        )
        .collect()
}
