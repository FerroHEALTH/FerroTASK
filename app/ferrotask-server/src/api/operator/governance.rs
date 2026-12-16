// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator API's reads that show no instance (`docs/architecture.md`
//! sections 10.5, 12, 25.8 and 25.10).
//!
//! They read the deployments with the ceiling in force, the depths of the
//! work queues with the scheduler's state, the acceptance and override
//! counts per artefact, and the operator actions the signed journal records.
//!
//! Each needs `admin-operator.r` and the operator role, as every operator
//! route does, and writes no access record: none reaches a patient's data
//! (section 11.5). The artefacts, their approvals, grants and load reports,
//! the `automation` setting that holds the deployment switch, and the held
//! commit points keep their one address in the REST API.

use axum::extract::RawQuery;
use axum::response::Response;
use ferrotask_engine::governance::Deployment;
use ferrotask_operator_api::governance::{DeploymentPage, DeploymentSummary};
use ferrotask_operator_api::settings::schema::ArtefactKind;
use ferrotask_operator_api::sort::{self, ActionKey, DeploymentKey, RateKey};
use ferrotask_store::deployment::{self, Listed};
use ferrotask_store::{audit, hook, queue};

use super::query::Admits;
use super::sorted;
use crate::api::Shared;
use crate::api::binding::{self, Page};
use crate::api::error::ApiError;
use crate::smart::guard::Acting;

/// The query parameters `list_deployments` admits.
pub const LIST_DEPLOYMENTS: Admits = Admits {
    operation: "list_deployments",
    once: &["offset", "fetch", sort::SORT, sort::ORDER],
    repeated: &[],
};

/// The query parameters `read_queues` admits: none.
pub const READ_QUEUES: Admits = Admits {
    operation: "read_queues",
    once: &[],
    repeated: &[],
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
    LIST_DEPLOYMENTS.check(query.as_deref())?;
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

/// `read_queues`: the depth of every work queue and the scheduler's state,
/// by the database clock.
///
/// # Errors
///
/// [`crate::api::error::proc::REQUEST`] for any query parameter, and
/// [`crate::api::error::proc::UNAVAILABLE`] when the store fails.
pub async fn read_queues(
    api: Shared,
    _acting: Acting,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    READ_QUEUES.check(query.as_deref())?;
    let report = queue::depths(api.store.pool())
        .await
        .map_err(|error| ApiError::store(&error))?;
    Ok(binding::read(&report, None))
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
    READ_RATES.check(query.as_deref())?;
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
    LIST_OPERATOR_ACTIONS.check(query.as_deref())?;
    let page = Page::of(query.as_deref())?;
    let sort = sorted::<ActionKey>(query.as_deref())?;
    let actions = audit::actions(api.store.pool(), sort, page.window())
        .await
        .map_err(|error| ApiError::store(&error))?;
    Ok(binding::read(&actions, None))
}
