// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator API's reads that show no instance (`docs/architecture.md`
//! sections 10.5, 12, 25.8 and 25.10).
//!
//! They read the counts of the executions by status and attention, the
//! deployments with the ceiling in force, the depths of the work queues
//! with the scheduler's state, each commit point waiting in
//! `commit pending` or `held`, the acceptance and override counts per
//! artefact, and the operator actions the signed journal records.
//!
//! Each needs `admin-operator.r` and the operator role, as every operator
//! route does, and writes no access record: none reaches a patient's data
//! (section 11.5). The artefacts, their approvals, grants and load reports,
//! the `automation` setting that holds the deployment switch, and the
//! release or discard of a held commit point keep their one address in the
//! REST API.

use axum::extract::RawQuery;
use axum::response::Response;
use ferrotask_engine::governance::Deployment;
use ferrotask_operator_api::governance::{
    CommitPointPage, DeploymentPage, DeploymentSummary, MAX_DAYS, WaitingCommit, WaitingState,
};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::{self, ActionKey, DeploymentKey, RateKey};
use ferrotask_store::commit::waiting;
use ferrotask_store::deployment::{self, Listed};
use ferrotask_store::{audit, daily, execution, hook, queue};

use crate::api::Shared;
use crate::api::binding::{self, Page, sorted};
use crate::api::error::{ApiError, proc};
use crate::api::query::Admits;
use crate::smart::guard::Acting;

/// The query parameters `list_deployments` admits.
pub const LIST_DEPLOYMENTS: Admits = Admits {
    operation: "list_deployments",
    once: &["offset", "fetch", sort::SORT, sort::ORDER],
    repeated: &[],
};

/// The query parameters `count_executions` admits.
pub const COUNT_EXECUTIONS: Admits = Admits {
    operation: "count_executions",
    once: &["ended_since"],
    repeated: &[],
};

/// The query parameters `read_queues` admits: none.
pub const READ_QUEUES: Admits = Admits {
    operation: "read_queues",
    once: &[],
    repeated: &[],
};

/// The query parameters `list_commit_points` admits.
pub const LIST_COMMIT_POINTS: Admits = Admits {
    operation: "list_commit_points",
    once: &["offset", "fetch"],
    repeated: &["state"],
};

/// The query parameters `read_rates` admits.
pub const READ_RATES: Admits = Admits {
    operation: "read_rates",
    once: &[sort::SORT, sort::ORDER],
    repeated: &[],
};

/// The query parameters `list_operator_actions` admits.
pub const LIST_OPERATOR_ACTIONS: Admits = Admits {
    operation: "list_operator_actions",
    once: &["offset", "fetch", sort::SORT, sort::ORDER],
    repeated: &[],
};

/// The deployment `listed` as an operator listing names it.
fn summary(listed: Listed) -> Result<DeploymentSummary, ApiError> {
    let deployment: Deployment =
        serde_json::from_str(&listed.current.settings).map_err(|error| ApiError::store(&error))?;
    // NOTE: docs/architecture.md section 10.2: a module's deployment ceiling defaults to `proposal`.
    let automation_ceiling = (listed.kind == ArtefactKind::Cds).then(|| {
        deployment
            .automation_ceiling
            .as_ref()
            .map_or("proposal", |ceiling| ceiling.as_str())
            .to_owned()
    });
    Ok(DeploymentSummary {
        uid: listed.deployment.as_str().to_owned(),
        version: listed.current.version,
        definition: listed.declared_id,
        kind: listed.kind,
        content_hash: hex::encode(&listed.current.artefact_hash),
        automation_ceiling,
        data_category: deployment.category(),
        deployed_by: listed.current.set_by,
        deployed_time: listed.current.set_at,
    })
}

/// `list_deployments`: one page of the deployments, each at its latest
/// version, in the order `sort` and `order` name, paged by `offset` and
/// `fetch`.
///
/// # Errors
///
/// [`crate::api::error::proc::REQUEST`] for a parameter it does not admit, or
/// paging or a sort that does not read, and [`crate::api::error::proc::UNAVAILABLE`] when the store fails.
pub async fn list_deployments(
    api: Shared,
    _acting: Acting,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let page = Page::of(query.as_deref())?;
    let sort = sorted::<DeploymentKey>(query.as_deref())?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let deployments = deployment::listed(&mut conn, sort, page.window())
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .map(summary)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(binding::read(&DeploymentPage { deployments }, None))
}

/// `count_executions`: the counts of active, attention and ended executions.
///
/// The ended ones are those ended since `ended_since`, an RFC 3339 instant,
/// or since the start of the current UTC day without it, by the database
/// clock.
///
/// The counts name no execution, so the read writes no access record
/// (`docs/architecture.md` sections 11.5 and 12).
///
/// # Errors
///
/// [`crate::api::error::proc::REQUEST`] for a parameter it does not admit
/// or an `ended_since` that is no RFC 3339 instant, and
/// [`crate::api::error::proc::UNAVAILABLE`] when the store fails.
pub async fn count_executions(
    api: Shared,
    _acting: Acting,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let ended_since = ended_since(query.as_deref())?;
    let mut conn = api
        .store
        .pool()
        .acquire()
        .await
        .map_err(|error| ApiError::store(&error))?;
    let counts = execution::listing::counted(&mut conn, ended_since)
        .await
        .map_err(|error| ApiError::store(&error))?;
    Ok(binding::read(&counts, None))
}

/// Reads `ended_since` from `query` as microseconds since the Unix epoch,
/// `None` when it is absent.
fn ended_since(query: Option<&str>) -> Result<Option<i64>, ApiError> {
    let refused = || ApiError::new(proc::REQUEST, "ended_since is an RFC 3339 instant");
    url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(name, _)| name == "ended_since")
        .map(|(_, value)| {
            value
                .parse::<jiff::Timestamp>()
                .map(jiff::Timestamp::as_microsecond)
                .map_err(|_unread| refused())
        })
        .transpose()
}

/// `read_queues`: the depth of every work queue and the scheduler's state,
/// by the database clock.
///
/// # Errors
///
/// [`crate::api::error::proc::REQUEST`] for any query parameter, and
/// [`crate::api::error::proc::UNAVAILABLE`] when the store fails.
pub async fn read_queues(api: Shared, _acting: Acting) -> Result<Response, ApiError> {
    let report = queue::depths(api.store.pool())
        .await
        .map_err(|error| ApiError::store(&error))?;
    Ok(binding::read(&report, None))
}

/// The query parameters `count_days` admits.
pub const COUNT_DAYS: Admits = Admits {
    operation: "count_days",
    once: &["days"],
    repeated: &[],
};

/// `count_days`: what happened on each of the last `days` days.
///
/// It counts the executions created, the commit points committed and the
/// cards issued and accepted on each day, today included, each a calendar
/// day in `locale.time_zone`, or in UTC while it is not set, by the
/// database clock.
///
/// The counts name no execution, so the read writes no access record
/// (`docs/architecture.md` sections 11.5 and 12).
///
/// # Errors
///
/// [`crate::api::error::proc::REQUEST`] for a parameter it does not admit
/// or a `days` that is no whole number from 1 to
/// [`ferrotask_operator_api::governance::MAX_DAYS`], and
/// [`crate::api::error::proc::UNAVAILABLE`] when the settings or the store
/// cannot be read.
pub async fn count_days(
    api: Shared,
    _acting: Acting,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let days = days(query.as_deref())?;
    let snapshot = api.settings()?;
    // NOTE: no specification governs the day an operator counts by: our own design, the deployment's zone.
    let time_zone = snapshot
        .groups()
        .locale
        .time_zone
        .clone()
        .unwrap_or_else(|| String::from("UTC"));
    let counts = daily::counted(api.store.pool(), &time_zone, days)
        .await
        .map_err(|error| ApiError::store(&error))?;
    Ok(binding::read(&counts, None))
}

/// Reads `days` from `query`, seven when it is absent.
fn days(query: Option<&str>) -> Result<u16, ApiError> {
    let refused = || ApiError::new(proc::REQUEST, "days is a whole number of days from 1 to 90");
    url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(name, _)| name == "days")
        .map_or(Ok(7), |(_, value)| {
            value
                .parse::<u16>()
                .ok()
                .filter(|days| (1..=MAX_DAYS).contains(days))
                .ok_or_else(refused)
        })
}

/// Reads the states `query` lists, every waiting state when it names none.
///
/// # Errors
///
/// [`proc::REQUEST`] for a `state` that names no waiting state.
fn waiting_states(query: Option<&str>) -> Result<Vec<WaitingState>, ApiError> {
    let mut states = Vec::new();
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        if name == "state" {
            let state = WaitingState::ALL
                .into_iter()
                .find(|state| state.as_str() == value)
                .ok_or_else(|| ApiError::new(proc::REQUEST, "state is commit_pending or held"))?;
            if !states.contains(&state) {
                states.push(state);
            }
        }
    }
    if states.is_empty() {
        states.extend(WaitingState::ALL);
    }
    Ok(states)
}

/// `list_commit_points`: one page of the commit points that wait.
///
/// It lists the states `state` names, `commit pending` and `held` when it
/// names none, paged by `offset` and `fetch`, each point with what its
/// last attempt brought back and never a CDR error body (sections 9.1,
/// 25.8 and 25.10).
///
/// # Errors
///
/// [`proc::REQUEST`] for a parameter it does not admit, a state it does
/// not list or paging that does not read, and [`proc::UNAVAILABLE`] when
/// the store fails.
pub async fn list_commit_points(
    api: Shared,
    _acting: Acting,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let states = waiting_states(query.as_deref())?;
    let page = Page::of(query.as_deref())?;
    let commit_points = waiting::points(api.store.pool(), &states, page.window())
        .await
        .map_err(|error| ApiError::store(&error))?
        .into_iter()
        .map(|point| WaitingCommit {
            commit_id: point.commit_id.to_string(),
            execution: point.execution.map(|uid| uid.to_string()),
            decision: point.decision.map(|uid| uid.to_string()),
            state: point.state,
            artefact: hex::encode(point.artefact_hash),
            template_id: point.template_id,
            attempts: point.attempts,
            cdr_status: point.cdr_status,
            refusal_class: point.refusal_class,
            request_id: point.request_id,
            next_attempt: point.next_attempt,
        })
        .collect();
    Ok(binding::read(&CommitPointPage { commit_points }, None))
}

/// `read_rates`: the cards each decision module issued and how many drew
/// an `accepted` or an `overridden` feedback item, in the order `sort` and
/// `order` name.
///
/// # Errors
///
/// [`crate::api::error::proc::REQUEST`] for a parameter it does not admit or a
/// sort that does not read, and
/// [`crate::api::error::proc::UNAVAILABLE`] when the store fails.
pub async fn read_rates(
    api: Shared,
    _acting: Acting,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let sort = sorted::<RateKey>(query.as_deref())?;
    let rates = hook::rates(api.store.pool(), sort)
        .await
        .map_err(|error| ApiError::store(&error))?;
    Ok(binding::read(&rates, None))
}

/// `list_operator_actions`: one page of the journal's live entries, in the
/// order `sort` and `order` name, newest first by default, paged by
/// `offset` and `fetch`.
///
/// # Errors
///
/// [`crate::api::error::proc::REQUEST`] for a parameter it does not admit, or
/// paging or a sort that does not read, and [`crate::api::error::proc::UNAVAILABLE`] when the store fails or an
/// entry does not read.
pub async fn list_operator_actions(
    api: Shared,
    _acting: Acting,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let page = Page::of(query.as_deref())?;
    let sort = sorted::<ActionKey>(query.as_deref())?;
    let actions = audit::actions(api.store.pool(), sort, page.window())
        .await
        .map_err(|error| ApiError::store(&error))?;
    Ok(binding::read(&actions, None))
}

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::governance::WaitingState;
    use http::StatusCode;

    use super::{ended_since, waiting_states};

    #[test]
    fn an_ended_count_starts_at_the_named_instant_or_the_day_without_one() {
        assert_eq!(None, ended_since(None).unwrap());
        assert_eq!(
            Some(1_797_465_600_000_000),
            ended_since(Some("ended_since=2026-12-17T01:00:00%2B01:00")).unwrap()
        );
    }

    #[test]
    fn an_ended_since_that_is_no_instant_is_refused() {
        for refused in ["2026-12-17", "today", "2026-12-17T00:00:00", ""] {
            let query = format!("ended_since={refused}");
            assert_eq!(
                StatusCode::BAD_REQUEST,
                ended_since(Some(&query)).unwrap_err().status(),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_listing_that_names_no_state_lists_both() {
        assert_eq!(
            WaitingState::ALL.to_vec(),
            waiting_states(Some("offset=0")).unwrap()
        );
        assert_eq!(WaitingState::ALL.to_vec(), waiting_states(None).unwrap());
    }

    #[test]
    fn each_named_state_is_listed_once() {
        assert_eq!(
            vec![WaitingState::Held],
            waiting_states(Some("state=held&state=held")).unwrap()
        );
        assert_eq!(
            vec![WaitingState::CommitPending],
            waiting_states(Some("state=commit_pending")).unwrap()
        );
    }

    #[test]
    fn a_state_that_does_not_wait_is_refused() {
        for query in [
            "state=intent",
            "state=committed",
            "state=commit+pending",
            "state=",
        ] {
            assert_eq!(
                StatusCode::BAD_REQUEST,
                waiting_states(Some(query)).unwrap_err().status(),
                "{query}"
            );
        }
    }
}
