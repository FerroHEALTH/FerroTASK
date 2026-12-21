// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Queues page and the moves on its waiting commit points
//! (`docs/architecture.md` section 12, "Queues").
//!
//! A point in `commit pending` is retried at once (section 25.8); a held
//! point is released or discarded once its halt is lifted, each with its
//! reason, which the server records as one decision per point (section
//! 25.10). The server checks the scope and role of each move.

use ferrotask_operator_api::governance::WaitingState;
use ferrotask_operator_api::halt::{PointDecision, PointOutcome};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ferrotask::{CallError, Failure, Ferrotask};
use crate::http::middleware::handle_inertia_requests::{ACTION_FAILURE, NOTICE};
use crate::views::operator::Signed;
use crate::views::part::Part;
use crate::views::queues::{self, Report};

/// The points one tab lists at most, the operator API's own bound.
const POINTS: u32 = 200;

/// The points one move takes at most.
const MAX_POINTS: usize = 200;

/// The tab of the Queues page an address names after `/queues`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    /// The held points.
    Held,
}

/// `GET /queues/{tab?}`: the lanes, the scheduler and the points in
/// `commit pending`, or the held points on `/queues/held`.
pub async fn index(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    Params(shown): Params<Option<Shown>>,
) -> Page {
    let tab = match shown {
        Some(Shown::Held) => WaitingState::Held,
        None => WaitingState::CommitPending,
    };
    let (report, points) = tokio::join!(
        ferrotask.queues(&token),
        ferrotask.commit_points(&token, tab, (0, POINTS)),
    );
    let page = queues::Page {
        tab,
        report: Part::of("queues", report, Report::from),
        points: Part::of("commit points", points, queues::points),
    };
    inertia::render("Queues", props! { page => page })
}

/// The points a retry names.
#[laravel::input]
#[validate(anyone)]
#[derive(Debug)]
pub struct RetryInput {
    /// The ids of the points.
    #[validate(required.message("points"), max_items(200), distinct, each(required, uuid))]
    points: Vec<String>,
}

/// What a decision on held points asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The points are committed after all.
    Release,
    /// The points are never committed.
    Discard,
}

/// The held points a decision names, what it decides and why.
#[laravel::input]
#[validate(anyone)]
#[derive(Debug)]
pub struct DecisionInput {
    /// The ids of the points.
    #[validate(required.message("points"), max_items(200), distinct, each(required, uuid))]
    points: Vec<String>,
    /// What is decided.
    #[validate(required.message("outcome"))]
    outcome: Outcome,
    /// Why, recorded with each point.
    #[validate(required.message("reason"), max_length(500).message("reason"))]
    reason: String,
}

/// The ids of `points`; the validation already held each to a UUID.
fn ids(points: &[String]) -> Vec<Uuid> {
    // NOTE: no specification governs this: our own design; `each(uuid)` refused any other, so a parse failure here marks nothing.
    points
        .iter()
        .take(MAX_POINTS)
        .filter_map(|point| Uuid::try_parse(point).ok())
        .collect()
}

/// Back to the page with `done` as its notice, or the first failure.
fn answered(done: &'static str, failure: Option<Failure>) -> Redirect {
    match failure {
        None => Redirect::back().with(NOTICE, done),
        Some(failure) => Redirect::back().with(ACTION_FAILURE, failure),
    }
}

/// The first failure of `results`, logged by its kind and status alone.
fn first_failure(results: Vec<Result<(), CallError>>, what: &'static str) -> Option<Failure> {
    results.into_iter().find_map(Result::err).map(|error| {
        let failure = error.failure();
        tracing::warn!(move_ = what, kind = ?failure.kind, status = ?failure.status, "a move on a commit point failed");
        failure
    })
}

/// `POST /queues/retry`: makes each named point in `commit pending` due
/// now, then goes back.
///
/// # Errors
/// Fails validation for no point, more than 200, or one that is no UUID.
pub async fn retry(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    Valid(input): Valid<RetryInput>,
) -> laravel::Result<Redirect> {
    let mut results = Vec::new();
    for id in ids(&input.points) {
        results.push(ferrotask.retry_pending(&token, id).await);
    }
    Ok(answered("pointsRetried", first_failure(results, "retry")))
}

/// `POST /queues/held`: releases or discards each named held point with the
/// reason, one decision per point, then goes back.
///
/// # Errors
/// Fails validation for no point, more than 200, one that is no UUID, no
/// outcome or no reason.
pub async fn decide(
    ferrotask: Inject<Ferrotask>,
    Signed(token): Signed,
    Valid(input): Valid<DecisionInput>,
) -> laravel::Result<Redirect> {
    let (outcome, done) = match input.outcome {
        Outcome::Release => (PointOutcome::Release, "pointsReleased"),
        Outcome::Discard => (PointOutcome::Discard, "pointsDiscarded"),
    };
    let decision = PointDecision {
        outcome,
        reason: input.reason,
    };
    let mut results = Vec::new();
    for id in ids(&input.points) {
        results.push(ferrotask.decide_held(&token, id, &decision).await);
    }
    Ok(answered(done, first_failure(results, "decision")))
}
