// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The event subscription routes on the ITS-REST binding (PROC 2.0.0
//! draft, `subscribe`, the binding class `SUBSCRIPTION` and rule R17;
//! `docs/architecture.md` section 11.1).
//!
//! `POST /subscription` takes a `SUBSCRIPTION` with its filter and
//! endpoint, `GET /subscription/{uid}` reads it, and `DELETE` ends it under
//! `If-Match` and keeps it. A subscription needs `admin-subscription` and,
//! for every definition its filter can match, the subscriber's
//! `execution-<definitionId>.r`; a filter that names no definition and no
//! execution can match every one, so it needs `execution-*.r`. Each subject
//! of the filter is resolved to its EHR as the subscriber, and stored by
//! its key. [`crate::subscription`] delivers the events.

use std::collections::BTreeSet;

use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ferrohealth_smart::openehr::smart_scopes::Permission;
use ferrotask_store::event_subscription::{
    self, NewSubscription, Stored, Subject, SubscriptionError,
};
use ferrotask_store::subject;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_proc::draft::proc_2_0::execution::subscription_filter::SubscriptionFilter;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::binding::{self, Created, Prefer, Tag};
use crate::api::error::{ApiError, proc};
use crate::api::{Principal, Shared, not_found, uid};
use crate::smart::table::Family;

/// The binding class `SUBSCRIPTION` as a request carries it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Subscribe {
    #[serde(rename = "_type")]
    _class: Option<String>,
    filter: SubscriptionFilter,
    endpoint: String,
}

/// The binding class `SUBSCRIPTION` as the service answers it.
#[derive(Debug, Serialize)]
struct Subscription {
    #[serde(rename = "_type")]
    class: &'static str,
    uid: HierObjectId,
    filter: SubscriptionFilter,
    endpoint: String,
    created_time: Iso8601DateTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_time: Option<Iso8601DateTime>,
}

impl From<Stored> for Subscription {
    fn from(stored: Stored) -> Self {
        Self {
            class: "SUBSCRIPTION",
            uid: HierObjectId::from(stored.id),
            filter: stored.filter,
            endpoint: stored.endpoint,
            created_time: Iso8601DateTime {
                value: stored.created,
            },
            ended_time: stored.ended.map(|value| Iso8601DateTime { value }),
        }
    }
}

/// The entity tag of a stored subscription.
fn tag_of(stored: &Stored) -> Tag {
    Tag::new(stored.id, stored.row_version)
}

/// The refusal that answers a store error.
fn refusal(error: SubscriptionError) -> ApiError {
    match error {
        SubscriptionError::NotFound => not_found(),
        ended @ SubscriptionError::Ended => ApiError::new(proc::STATE, ended.to_string()),
        conflict @ SubscriptionError::Conflict => ApiError::new(proc::STALE, conflict.to_string()),
        error => ApiError::store(&error),
    }
}

/// The definitions the filter can match that the subscriber's
/// `execution-` scopes must cover: those it names, those of the executions
/// it names, or every one (`None`).
async fn reach(api: &Shared, filter: &SubscriptionFilter) -> Result<Option<Vec<String>>, ApiError> {
    if let Some(definitions) = &filter.definitions {
        return Ok(Some(
            definitions
                .iter()
                .map(|definition| definition.value.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        ));
    }
    let Some(executions) = &filter.executions else {
        return Ok(None);
    };
    let ids = executions
        .iter()
        .map(|execution| uid(execution.value()))
        .collect::<Result<Vec<Uuid>, _>>()?;
    let found: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT w.execution_id, a.declared_id FROM work_plan_execution w \
         JOIN artefact a ON a.content_hash = w.artefact_hash WHERE w.execution_id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(api.store.pool())
    .await
    .map_err(|error| ApiError::store(&error))?;
    if found.len() != ids.iter().collect::<BTreeSet<_>>().len() {
        return Err(not_found());
    }
    Ok(Some(
        found
            .into_iter()
            .map(|(_, definition)| definition)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
    ))
}

/// Checks the filter's own rules: `Inv_from_sequence_single`, and an
/// `https` endpoint.
fn checked(subscribe: &Subscribe) -> Result<(), ApiError> {
    let filter = &subscribe.filter;
    // NOTE: PROC 2.0.0 draft, SUBSCRIPTION_FILTER, Inv_from_sequence_single.
    if filter.from_sequence.is_some() && filter.executions.as_ref().map_or(0, Vec::len) != 1 {
        return Err(ApiError::new(
            proc::PARAMETER,
            "Inv_from_sequence_single: from_sequence needs exactly one execution",
        ));
    }
    let endpoint = url::Url::parse(&subscribe.endpoint)
        .map_err(|_not_url| ApiError::new(proc::PARAMETER, "the endpoint is no URL"))?;
    if endpoint.scheme() != "https" {
        return Err(ApiError::new(
            proc::PARAMETER,
            "the endpoint is no https URL (SUBSCRIPTION.endpoint)",
        ));
    }
    Ok(())
}

/// `POST /subscription`: the PROC 2.0.0 draft's `subscribe`, `201` with
/// `Location: /subscription/{uid}`.
///
/// # Errors
///
/// [`proc::REQUEST`] for a body that does not read, [`proc::PARAMETER`]
/// for a filter that breaks `Inv_from_sequence_single` or an endpoint that
/// is no `https` URL, [`proc::FORBIDDEN`] when the subscriber may not see
/// an execution the filter can match, [`proc::NOT_FOUND`] for an execution
/// the filter names that does not exist, [`proc::SUBJECT`] for a subject
/// whose EHR cannot be resolved, [`proc::CDR`] and [`proc::UNAVAILABLE`].
pub async fn subscribe(
    api: Shared,
    principal: Principal,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    if !api.subscriptions {
        return Err(ApiError::new(
            proc::UNAVAILABLE,
            "this deployment configures no [credentials.outbound] roots to deliver events over",
        ));
    }
    let subscribe: Subscribe = binding::json(&body)?;
    checked(&subscribe)?;
    let covered = reach(&api, &subscribe.filter).await?;
    for definition in covered.as_deref().unwrap_or(&["*".to_owned()]) {
        principal.covers(Family::Execution, Permission::Read, definition, None)?;
    }
    let mut keys = Vec::new();
    for party in subscribe.filter.subjects.iter().flatten() {
        let ehr = crate::api::subjects::ehr_of_party(&principal, party.clone()).await?;
        let key = subject::key_for(api.store.pool(), ehr.value(), &api.lookup, &api.kek)
            .await
            .map_err(|error| ApiError::store(&error))?;
        keys.push((key, party));
    }
    let subjects: Vec<Subject<'_>> = keys
        .iter()
        .map(|(key, party_ref)| Subject { key, party_ref })
        .collect();
    let id = Uuid::now_v7();
    event_subscription::create(
        api.store.pool(),
        &NewSubscription {
            id,
            subscriber: principal.person.subject(),
            endpoint: &subscribe.endpoint,
            filter: &subscribe.filter,
            covered: covered.as_deref(),
            subjects: &subjects,
        },
    )
    .await
    .map_err(refusal)?;
    let stored = read(&api, id).await?;
    let tag = tag_of(&stored);
    Ok(Created {
        location: format!("/subscription/{id}"),
        tag: Some(tag),
        identifier: HierObjectId::from(id),
        representation: Subscription::from(stored),
    }
    .answer(Prefer::of(&headers)))
}

/// The subscription `id`.
async fn read(api: &Shared, id: Uuid) -> Result<Stored, ApiError> {
    event_subscription::read(api.store.pool(), id, &api.kek)
        .await
        .map_err(refusal)?
        .ok_or_else(not_found)
}

/// `GET /subscription/{uid}`: the subscription, ended or not, with the
/// subjects of its filter whose keys still exist.
///
/// # Errors
///
/// [`proc::REQUEST`] for a uid that is no UUID, [`proc::NOT_FOUND`] for no
/// such subscription, and [`proc::UNAVAILABLE`].
pub async fn get(
    api: Shared,
    _principal: Principal,
    Path(text): Path<String>,
) -> Result<Response, ApiError> {
    let stored = read(&api, uid(&text)?).await?;
    let tag = tag_of(&stored);
    Ok(binding::read(&Subscription::from(stored), Some(&tag)))
}

/// `DELETE /subscription/{uid}`: ends the subscription under `If-Match`,
/// recording `ended_time` and keeping it (PROC 2.0.0 draft, "REST binding
/// (ITS)"); no event is delivered for it after.
///
/// # Errors
///
/// [`proc::IF_MATCH`] and [`proc::STALE`], [`proc::NOT_FOUND`] for no such
/// subscription, [`proc::STATE`] for one already ended, and
/// [`proc::UNAVAILABLE`].
pub async fn end(
    api: Shared,
    _principal: Principal,
    Path(text): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    binding::no_committer(&headers)?;
    let stored = read(&api, uid(&text)?).await?;
    tag_of(&stored).check(&headers)?;
    if stored.ended.is_some() {
        return Err(refusal(SubscriptionError::Ended));
    }
    event_subscription::end(api.store.pool(), stored.id, stored.row_version)
        .await
        .map_err(refusal)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

impl crate::api::Routes {
    /// The subscription routes: `subscribe`, its read and its end.
    pub(super) fn subscriptions(self) -> Self {
        use axum::http::Method;
        self.route(&Method::POST, "/subscription", "subscribe", subscribe)
            .route(&Method::GET, "/subscription/{uid}", "get_subscription", get)
            .route(
                &Method::DELETE,
                "/subscription/{uid}",
                "end_subscription",
                end,
            )
    }
}

impl crate::api::Api {
    /// The API, taking event subscriptions: the replica runs the delivery
    /// lane ([`crate::subscription`]) that posts their events.
    #[must_use]
    pub fn with_subscriptions(mut self) -> Self {
        self.subscriptions = true;
        self
    }
}
